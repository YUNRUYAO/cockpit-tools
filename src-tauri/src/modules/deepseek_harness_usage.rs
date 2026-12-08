//! DeepSeek Harness local session token usage tracker.
//!
//! Scans `~/.dsh/sessions/**/session*.jsonl(.zstd)` (and companion `storages/workspace.json`
//! and `storages/session_projcache/sessions/*.json`) strictly read-only, caching parsed
//! per-step telemetry inside Cockpit Tools' own data folder (`deepseek_harness_usage/`).
//!
//! Historical token usage of sessions that are later deleted in DeepSeek Harness is
//! preserved automatically across both incremental syncs and full rebuilds.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::modules::account;
use crate::modules::antigravity_token_usage::types::{
    DatePreset, ExactTokenTotals, HeatmapDayPoint, TimeBucketPoint, TimeGranularity,
};

const STORAGE_SUBDIR: &str = "deepseek_harness_usage";
const SETTINGS_FILE_NAME: &str = "settings.json";
const CACHE_FILE_NAME: &str = "session_cache_v1.json";
const CACHE_SCHEMA_VERSION: u32 = 1;
const RECENT_SCAN_REUSE_WINDOW: Duration = Duration::from_millis(2_500);
const MAX_SANE_TTFT_MS: u64 = 600_000;
const MAX_SANE_DECODE_MS: u64 = 3_600_000;

// ---------------------------------------------------------------------------
// Public IPC Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekHarnessUsageSettings {
    pub custom_data_dir: Option<String>,
    pub effective_data_dir: String,
    pub default_data_dir: String,
    pub is_custom_data_dir: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekHarnessQueryRequest {
    pub preset: Option<DatePreset>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub granularity: Option<TimeGranularity>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub workspace: Option<String>,
    pub search: Option<String>,
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
    pub page: Option<usize>,
    pub page_size: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekHarnessKpi {
    pub total_sessions: usize,
    pub active_sessions: usize,
    pub archived_sessions: usize,
    pub deleted_sessions: usize,
    pub total_turns: usize,
    pub total_steps: usize,
    pub total_tool_calls: usize,
    pub exact: ExactTokenTotals,
    pub cache_hit_rate_percent: f64,
    pub avg_ttft_ms: Option<f64>,
    pub avg_decode_tps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekModelUsageSummary {
    pub model_id: String,
    pub providers: Vec<String>,
    pub session_count: usize,
    pub step_count: usize,
    pub exact: ExactTokenTotals,
    pub share_percent: f64,
    pub avg_ttft_ms: Option<f64>,
    pub avg_decode_tps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekProviderUsageSummary {
    pub provider: String,
    pub models: Vec<String>,
    pub session_count: usize,
    pub step_count: usize,
    pub exact: ExactTokenTotals,
    pub share_percent: f64,
    pub avg_ttft_ms: Option<f64>,
    pub avg_decode_tps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekWorkspaceUsageSummary {
    pub workspace_key: String,
    pub workspace_path: String,
    pub workspace_name: String,
    pub session_count: usize,
    pub step_count: usize,
    pub exact: ExactTokenTotals,
    pub share_percent: f64,
    pub last_active_time: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekCatalogOption {
    pub value: String,
    pub label: String,
    pub sublabel: Option<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekFilterOptions {
    pub models: Vec<DeepSeekCatalogOption>,
    pub providers: Vec<DeepSeekCatalogOption>,
    pub workspaces: Vec<DeepSeekCatalogOption>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekScanMetadata {
    pub data_dir: String,
    pub data_dir_exists: bool,
    pub scanned_at: String,
    pub scan_duration_ms: u64,
    pub total_session_files: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
    pub deleted_sessions_preserved: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekUsageSummaryResponse {
    pub kpi: DeepSeekHarnessKpi,
    pub by_model: Vec<DeepSeekModelUsageSummary>,
    pub by_provider: Vec<DeepSeekProviderUsageSummary>,
    pub by_workspace: Vec<DeepSeekWorkspaceUsageSummary>,
    pub trend: Vec<TimeBucketPoint>,
    pub heatmap: Vec<HeatmapDayPoint>,
    pub filter_options: DeepSeekFilterOptions,
    pub scan: DeepSeekScanMetadata,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekSessionSummaryItem {
    pub session_id: String,
    pub title: String,
    pub preview: String,
    pub status: String, // "active" | "archived" | "deleted"
    pub agent_preset: String,
    pub delegation_depth: u32,
    pub workspace_path: String,
    pub workspace_name: String,
    pub created_at: Option<String>,
    pub last_modified_time: String,
    pub turn_count: usize,
    pub step_count: usize,
    pub tool_call_count: usize,
    pub primary_model: String,
    pub primary_provider: String,
    pub models: Vec<String>,
    pub providers: Vec<String>,
    pub exact: ExactTokenTotals,
    pub avg_ttft_ms: Option<f64>,
    pub avg_decode_tps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekSessionListResponse {
    pub items: Vec<DeepSeekSessionSummaryItem>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub total_pages: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekStepRecord {
    pub seq: u64,
    pub turn: u32,
    pub step: u32,
    pub timestamp: Option<String>,
    pub provider: String,
    pub model: String,
    pub message_id: String,
    pub exact: ExactTokenTotals,
    pub ttft_ms: Option<u64>,
    pub decode_ms: Option<u64>,
    pub decode_tps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekSessionDetailResponse {
    pub summary: DeepSeekSessionSummaryItem,
    pub by_model: Vec<DeepSeekModelUsageSummary>,
    pub by_provider: Vec<DeepSeekProviderUsageSummary>,
    pub steps: Vec<DeepSeekStepRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekHarnessBundleResponse {
    pub summary: DeepSeekUsageSummaryResponse,
    pub sessions: DeepSeekSessionListResponse,
    pub settings: DeepSeekHarnessUsageSettings,
}

// ---------------------------------------------------------------------------
// Internal Persistent Cache Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedSettings {
    #[serde(default)]
    custom_data_dir: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct FileFingerprint {
    size: u64,
    mtime_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CachedStep {
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    turn: u32,
    #[serde(default)]
    step: u32,
    #[serde(default)]
    ts: i64, // epoch ms
    #[serde(default)]
    p: String, // provider
    #[serde(default)]
    m: String, // model
    #[serde(default, skip_serializing_if = "String::is_empty")]
    mid: String, // message id
    #[serde(default)]
    i: u64, // uncached input tokens
    #[serde(default)]
    o: u64, // non-reasoning output tokens
    #[serde(default)]
    r: u64, // reasoning/thinking tokens
    #[serde(default)]
    cr: u64, // cache read tokens
    #[serde(default)]
    cw: u64, // cache write tokens
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ttft: Option<u64>, // ms
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dms: Option<u64>, // decode ms
}

impl CachedStep {
    fn exact(&self) -> ExactTokenTotals {
        let total = self
            .i
            .saturating_add(self.o)
            .saturating_add(self.r)
            .saturating_add(self.cr)
            .saturating_add(self.cw);
        ExactTokenTotals {
            input_tokens: self.i,
            output_tokens: self.o,
            thinking_tokens: self.r,
            cache_read_tokens: self.cr,
            cache_write_tokens: self.cw,
            total_tokens: total,
        }
    }

    fn raw_output_tokens(&self) -> u64 {
        self.o.saturating_add(self.r)
    }

    fn decode_tps(&self) -> Option<f64> {
        let dms = self.dms?;
        let out = self.raw_output_tokens();
        if dms == 0 || out == 0 {
            return None;
        }
        Some((out as f64) * 1000.0 / (dms as f64))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedSession {
    session_id: String,
    #[serde(default)]
    source_path: String,
    #[serde(default)]
    fingerprint: FileFingerprint,
    #[serde(default)]
    title: String,
    #[serde(default)]
    preview: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    agent_preset: String,
    #[serde(default)]
    delegation_depth: u32,
    #[serde(default)]
    created_at_ms: Option<i64>,
    #[serde(default)]
    last_modified_ms: i64,
    #[serde(default)]
    turn_count: usize,
    #[serde(default)]
    tool_call_count: usize,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    steps: Vec<CachedStep>,
}

impl CachedSession {
    fn has_meaningful_usage(&self) -> bool {
        !self.steps.is_empty()
            && self
                .steps
                .iter()
                .any(|s| s.exact().total_tokens > 0)
    }

    fn status(&self) -> &'static str {
        if self.deleted {
            "deleted"
        } else if self.archived {
            "archived"
        } else {
            "active"
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedCacheFile {
    version: u32,
    data_dir: String,
    saved_at: String,
    sessions: HashMap<String, CachedSession>,
}

#[derive(Debug, Clone)]
struct ScanResult {
    sessions: Vec<CachedSession>,
    meta: DeepSeekScanMetadata,
}

#[derive(Clone)]
struct SnapshotEntry {
    storage_dir: PathBuf,
    custom_data_dir: Option<String>,
    completed_at: Instant,
    scan: Arc<ScanResult>,
}

struct ScannerState {
    storage_dir: PathBuf,
    custom_data_dir: Option<String>,
    cache: HashMap<String, CachedSession>,
    cache_loaded: bool,
}

static SNAPSHOT_STORE: OnceLock<RwLock<Option<SnapshotEntry>>> = OnceLock::new();
static SCAN_COORDINATOR: OnceLock<Mutex<Option<ScannerState>>> = OnceLock::new();

fn snapshot_lock() -> &'static RwLock<Option<SnapshotEntry>> {
    SNAPSHOT_STORE.get_or_init(|| RwLock::new(None))
}

fn coordinator_lock() -> &'static Mutex<Option<ScannerState>> {
    SCAN_COORDINATOR.get_or_init(|| Mutex::new(None))
}

// ---------------------------------------------------------------------------
// Paths & Settings Helpers
// ---------------------------------------------------------------------------

pub fn get_default_dsh_data_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".dsh")
}

fn sanitize_custom_dir(raw: Option<&str>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn resolve_storage_dir() -> Result<PathBuf, String> {
    Ok(account::get_data_dir()?.join(STORAGE_SUBDIR))
}

fn read_persisted_settings(storage_dir: &Path) -> PersistedSettings {
    let path = storage_dir.join(SETTINGS_FILE_NAME);
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<PersistedSettings>(&raw).ok())
        .unwrap_or_default()
}

fn atomic_write_bytes(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create dir {}: {e}", parent.display()))?;
    }
    let tmp = dest.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        Utc::now().timestamp_subsec_nanos()
    ));
    let res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        if fs::rename(&tmp, dest).is_err() {
            let _ = fs::remove_file(dest);
            fs::rename(&tmp, dest)?;
        }
        Ok(())
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to write {}: {err}", dest.display()));
    }
    Ok(())
}

fn write_persisted_settings(storage_dir: &Path, settings: &PersistedSettings) -> Result<(), String> {
    let mut raw = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed to serialize settings: {e}"))?;
    raw.push('\n');
    atomic_write_bytes(&storage_dir.join(SETTINGS_FILE_NAME), raw.as_bytes())
}

fn build_settings_snapshot(custom_data_dir: Option<&str>) -> DeepSeekHarnessUsageSettings {
    let clean_custom = sanitize_custom_dir(custom_data_dir);
    let default_dir = get_default_dsh_data_dir().to_string_lossy().to_string();
    let (effective_data_dir, is_custom_data_dir) = match &clean_custom {
        Some(custom) => (custom.clone(), true),
        None => (default_dir.clone(), false),
    };
    DeepSeekHarnessUsageSettings {
        custom_data_dir: clean_custom,
        effective_data_dir,
        default_data_dir: default_dir,
        is_custom_data_dir,
    }
}

fn load_persisted_cache(storage_dir: &Path, expected_data_dir: &str) -> HashMap<String, CachedSession> {
    let path = storage_dir.join(CACHE_FILE_NAME);
    let Ok(raw) = fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<PersistedCacheFile>(&raw) else {
        return HashMap::new();
    };
    if parsed.version != CACHE_SCHEMA_VERSION {
        return HashMap::new();
    }
    if !expected_data_dir.is_empty() && !parsed.data_dir.is_empty() && parsed.data_dir != expected_data_dir {
        return HashMap::new();
    }
    parsed.sessions
}

fn save_persisted_cache(
    storage_dir: &Path,
    data_dir: &str,
    sessions: &HashMap<String, CachedSession>,
) -> Result<(), String> {
    let payload = PersistedCacheFile {
        version: CACHE_SCHEMA_VERSION,
        data_dir: data_dir.to_string(),
        saved_at: Utc::now().to_rfc3339(),
        sessions: sessions.clone(),
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to serialize DeepSeek Harness cache: {e}"))?;
    atomic_write_bytes(&storage_dir.join(CACHE_FILE_NAME), &bytes)
}

// ---------------------------------------------------------------------------
// DeepSeek Harness File Discovery & Parsing
// ---------------------------------------------------------------------------

fn file_fingerprint(path: &Path) -> Option<FileFingerprint> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Some(FileFingerprint {
        size: meta.len(),
        mtime_ms,
    })
}

fn is_session_log_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.starts_with("session.")
        && (lower.ends_with(".jsonl.zstd")
            || lower.ends_with(".jsonl.zst")
            || lower.ends_with(".jsonl"))
}

fn is_zstd_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|s| {
            let l = s.to_ascii_lowercase();
            l.ends_with(".zstd") || l.ends_with(".zst")
        })
        .unwrap_or(false)
}

fn discover_session_files(dsh_dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let sessions_root = dsh_dir.join("sessions");
    if !sessions_root.is_dir() {
        return found;
    }
    let mut stack = vec![sessions_root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() && is_session_log_file(&path) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

#[derive(Debug, Default)]
struct WorkspaceMetaIndex {
    archived_session_ids: HashSet<String>,
    session_workspace_paths: HashMap<String, String>,
}

fn read_workspace_meta_index(dsh_dir: &Path) -> WorkspaceMetaIndex {
    let mut idx = WorkspaceMetaIndex::default();
    let path = dsh_dir.join("storages").join("workspace.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return idx;
    };
    let Ok(root) = serde_json::from_str::<Value>(&raw) else {
        return idx;
    };
    if let Some(archived) = root
        .pointer("/global/archivedSessionIds")
        .and_then(Value::as_array)
    {
        for item in archived {
            if let Some(id) = item.as_str() {
                idx.archived_session_ids.insert(id.to_string());
            }
        }
    }
    if let Some(workspaces) = root
        .pointer("/tables/workspaces")
        .and_then(Value::as_object)
    {
        for ws in workspaces.values() {
            let ws_path = ws
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if ws_path.is_empty() {
                continue;
            }
            if let Some(sids) = ws.get("sessionIds").and_then(Value::as_array) {
                for sid in sids {
                    if let Some(id) = sid.as_str() {
                        idx.session_workspace_paths
                            .insert(id.to_string(), ws_path.clone());
                    }
                }
            }
        }
    }
    idx
}

#[derive(Debug, Default)]
struct ProjcacheFallback {
    session_id: String,
    title: String,
    preview: String,
    cwd: String,
    agent_preset: String,
    created_at_ms: Option<i64>,
    last_modified_ms: Option<i64>,
    turns: usize,
    steps: usize,
    provider: String,
    model: String,
    uncached_input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    ttft_ms: Option<u64>,
    decode_ms: Option<u64>,
}

fn read_projcache_map(dsh_dir: &Path) -> HashMap<String, ProjcacheFallback> {
    let mut map = HashMap::new();
    let dir = dsh_dir
        .join("storages")
        .join("session_projcache")
        .join("sessions");
    let Ok(entries) = fs::read_dir(&dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(root) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let record = match root.get("record") {
            Some(r) => r,
            None => continue,
        };
        let rows = record.get("rows");
        let ident = record.get("identity");

        let created_at_ms = ident.and_then(|i| i.get("createdAt")).and_then(Value::as_i64);
        let cwd = rows
            .and_then(|r| r.pointer("/workingDirectory/val"))
            .and_then(Value::as_str)
            .or_else(|| ident.and_then(|i| i.get("cwd")).and_then(Value::as_str))
            .unwrap_or("")
            .trim()
            .to_string();
        let title = rows
            .and_then(|r| r.pointer("/title/val"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let preview = rows
            .and_then(|r| r.pointer("/titleInput/val/first/text"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let agent_preset = rows
            .and_then(|r| r.pointer("/agentPreset/val"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let last_modified_ms = rows
            .and_then(|r| r.pointer("/timeContext/val/lastMessageTime"))
            .and_then(Value::as_i64)
            .or_else(|| {
                rows.and_then(|r| r.pointer("/sessionListMetadata/val/lastPromptAt"))
                    .and_then(Value::as_i64)
            })
            .or(created_at_ms);

        let provider = rows
            .and_then(|r| r.pointer("/modelSelection/val/lastUsed/provider"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let model = rows
            .and_then(|r| r.pointer("/modelSelection/val/lastUsed/model"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        let totals = rows.and_then(|r| r.pointer("/tokenUsage/val/totals"));
        let uncached_input = totals
            .and_then(|t| t.get("uncachedInputTokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = totals
            .and_then(|t| t.get("outputTokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_read = totals
            .and_then(|t| t.get("cacheReadTokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_write = totals
            .and_then(|t| t.get("cacheWriteTokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let stats = rows.and_then(|r| r.pointer("/sessionStats/val"));
        let turns = stats
            .and_then(|s| s.get("turns"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let steps = stats
            .and_then(|s| s.get("steps"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let ttft_ms = stats
            .and_then(|s| s.get("ttftMs"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0);
        let decode_ms = stats
            .and_then(|s| s.get("decodeMs"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0);

        map.insert(
            stem.to_string(),
            ProjcacheFallback {
                session_id: stem.to_string(),
                title,
                preview,
                cwd,
                agent_preset,
                created_at_ms,
                last_modified_ms,
                turns,
                steps,
                provider,
                model,
                uncached_input,
                output,
                cache_read,
                cache_write,
                ttft_ms,
                decode_ms,
            },
        );
    }
    map
}

fn extract_first_stream_time(stream: Option<&Value>) -> Option<i64> {
    let arr = stream?.as_array()?;
    let mut earliest: Option<i64> = None;
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if item_type == "chunk" {
            let chunk_type = obj
                .get("chunk")
                .and_then(|c| c.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(chunk_type, "usage" | "finish") {
                continue;
            }
            if let Some(t) = obj.get("time").and_then(Value::as_i64) {
                earliest = Some(earliest.map_or(t, |e| e.min(t)));
            }
        } else if let Some(t) = obj
            .get("time0")
            .or_else(|| obj.get("time"))
            .and_then(Value::as_i64)
        {
            earliest = Some(earliest.map_or(t, |e| e.min(t)));
        }
    }
    earliest
}

fn extract_user_text(data: &Value) -> Option<String> {
    let source_kind = data
        .pointer("/source/kind")
        .and_then(Value::as_str)
        .unwrap_or("");
    if source_kind != "user" {
        return None;
    }
    let content = data.get("content")?.as_array()?;
    let mut parts = Vec::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(text) = block.get("text").and_then(Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() && !trimmed.starts_with("<system-reminder>") {
                    parts.push(trimmed);
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let cleaned = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (idx, ch) in cleaned.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn parse_session_jsonl_reader<R: Read>(
    reader: R,
    fallback_session_id: &str,
    source_path: &Path,
    fingerprint: FileFingerprint,
) -> Result<CachedSession, String> {
    let mut buf_reader = BufReader::new(reader);
    let mut session = CachedSession {
        session_id: fallback_session_id.to_string(),
        source_path: source_path.to_string_lossy().to_string(),
        fingerprint,
        last_modified_ms: fingerprint.mtime_ms,
        ..CachedSession::default()
    };

    let mut step_starts: HashMap<(u32, u32), i64> = HashMap::new();
    let mut fallback_provider = String::new();
    let mut fallback_model = String::new();
    let mut seen_turns: HashSet<u32> = HashSet::new();
    let mut line_buf = String::new();
    let mut first_line = true;

    loop {
        line_buf.clear();
        let bytes_read = match buf_reader.read_line(&mut line_buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                // If we already parsed steps from a live actively-written zstd file,
                // keep what we have instead of failing the whole scan.
                if !session.steps.is_empty() {
                    break;
                }
                return Err(format!("Failed reading {}: {err}", source_path.display()));
            }
        };
        if bytes_read == 0 {
            break;
        }
        let mut line = line_buf.trim();
        if first_line {
            first_line = false;
            line = line.trim_start_matches('\u{feff}');
        }
        if line.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(event_type) = obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        let event_time = obj.get("time").and_then(Value::as_i64);
        if let Some(t) = event_time {
            if t > session.last_modified_ms {
                session.last_modified_ms = t;
            }
        }

        match event_type {
            "session" => {
                if let Some(id) = obj.get("id").and_then(Value::as_str) {
                    if !id.trim().is_empty() {
                        session.session_id = id.trim().to_string();
                    }
                }
                if let Some(created) = obj.get("createdAt").and_then(Value::as_i64) {
                    session.created_at_ms = Some(created);
                    if created > session.last_modified_ms {
                        session.last_modified_ms = created;
                    }
                }
                if let Some(cwd) = obj.get("cwd").and_then(Value::as_str) {
                    if !cwd.trim().is_empty() {
                        session.cwd = cwd.trim().to_string();
                    }
                }
                if let Some(preset) = obj.get("agentPreset").and_then(Value::as_str) {
                    if !preset.trim().is_empty() {
                        session.agent_preset = preset.trim().to_string();
                    }
                }
                if let Some(depth) = obj.get("delegationDepth").and_then(Value::as_u64) {
                    session.delegation_depth = depth as u32;
                }
            }
            "agent-preset/selected" => {
                if let Some(preset) = obj.pointer("/data/agentPreset").and_then(Value::as_str) {
                    if !preset.trim().is_empty() {
                        session.agent_preset = preset.trim().to_string();
                    }
                }
            }
            "session/title" => {
                if let Some(title) = obj.pointer("/data/title").and_then(Value::as_str) {
                    let trimmed = title.trim();
                    if !trimmed.is_empty() {
                        session.title = trimmed.to_string();
                    }
                }
            }
            "user/message" => {
                if session.preview.is_empty() {
                    if let Some(data) = obj.get("data") {
                        if let Some(text) = extract_user_text(data) {
                            session.preview = truncate_chars(&text, 160);
                        }
                    }
                }
            }
            "step/start" => {
                if let (Some(turn), Some(step), Some(t)) = (
                    obj.pointer("/data/turn").and_then(Value::as_u64),
                    obj.pointer("/data/step").and_then(Value::as_u64),
                    event_time,
                ) {
                    step_starts.insert((turn as u32, step as u32), t);
                }
            }
            "request/context" | "request/header" => {
                let provider = obj
                    .pointer("/data/provider")
                    .or_else(|| obj.pointer("/data/header/config/provider"))
                    .and_then(Value::as_str);
                let model = obj
                    .pointer("/data/model")
                    .or_else(|| obj.pointer("/data/header/config/model"))
                    .and_then(Value::as_str);
                if let Some(p) = provider {
                    if !p.trim().is_empty() {
                        fallback_provider = p.trim().to_string();
                    }
                }
                if let Some(m) = model {
                    if !m.trim().is_empty() {
                        fallback_model = m.trim().to_string();
                    }
                }
            }
            "tool/call" => {
                session.tool_call_count = session.tool_call_count.saturating_add(1);
            }
            "assistant/message" => {
                let Some(data) = obj.get("data") else {
                    continue;
                };
                let Some(usage) = data.get("usage").and_then(Value::as_object) else {
                    continue;
                };

                let input = usage
                    .get("inputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let raw_output = usage
                    .get("outputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let cache_read = usage
                    .get("cacheReadTokens")
                    .or_else(|| usage.get("cachedInputTokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let cache_write = usage
                    .get("cacheWriteTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let raw_reasoning = usage
                    .get("reasoningTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);

                // In DeepSeek Harness, `outputTokens` includes `reasoningTokens` (verified against
                // `totalTokens == inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens`).
                // Separate pure visible output vs reasoning so totalTokens is never double-counted.
                let (output, reasoning) = if raw_output == 0 && raw_reasoning > 0 {
                    (0, raw_reasoning)
                } else {
                    let r = raw_reasoning.min(raw_output);
                    (raw_output.saturating_sub(r), r)
                };

                if input == 0 && output == 0 && reasoning == 0 && cache_read == 0 && cache_write == 0
                {
                    continue;
                }

                let turn = data.get("turn").and_then(Value::as_u64).unwrap_or(0) as u32;
                let step = data.get("step").and_then(Value::as_u64).unwrap_or(0) as u32;
                if turn > 0 {
                    seen_turns.insert(turn);
                }

                let seq = obj.get("seq").and_then(Value::as_u64).unwrap_or(0);
                let ts = event_time
                    .or(session.created_at_ms)
                    .unwrap_or(fingerprint.mtime_ms);

                let provider = data
                    .pointer("/message/source/provider")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| {
                        if fallback_provider.is_empty() {
                            "unknown".to_string()
                        } else {
                            fallback_provider.clone()
                        }
                    });
                let model = data
                    .pointer("/message/source/model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| {
                        if fallback_model.is_empty() {
                            "unknown".to_string()
                        } else {
                            fallback_model.clone()
                        }
                    });
                let message_id = data
                    .pointer("/message/id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();

                let first_chunk_ms = extract_first_stream_time(data.get("stream"));
                let ttft = match (step_starts.get(&(turn, step)), first_chunk_ms) {
                    (Some(&start_ms), Some(first_ms)) if first_ms >= start_ms => {
                        let diff = (first_ms - start_ms) as u64;
                        if diff > 0 && diff <= MAX_SANE_TTFT_MS {
                            Some(diff)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                let dms = match (first_chunk_ms, event_time) {
                    (Some(first_ms), Some(end_ms)) if end_ms > first_ms => {
                        let diff = (end_ms - first_ms) as u64;
                        if diff > 0 && diff <= MAX_SANE_DECODE_MS {
                            Some(diff)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };

                session.steps.push(CachedStep {
                    seq,
                    turn,
                    step,
                    ts,
                    p: provider,
                    m: model,
                    mid: message_id,
                    i: input,
                    o: output,
                    r: reasoning,
                    cr: cache_read,
                    cw: cache_write,
                    ttft,
                    dms,
                });
            }
            _ => {}
        }
    }

    session.turn_count = seen_turns.len();
    if session.title.is_empty() && !session.preview.is_empty() {
        session.title = truncate_chars(&session.preview, 48);
    }
    Ok(session)
}

fn parse_session_file(path: &Path, fingerprint: FileFingerprint) -> Result<CachedSession, String> {
    let fallback_id = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or("unknown-session")
        .to_string();
    let file =
        File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
    if is_zstd_path(path) {
        let decoder = zstd::stream::read::Decoder::new(BufReader::new(file))
            .map_err(|e| format!("Failed to create zstd decoder for {}: {e}", path.display()))?;
        parse_session_jsonl_reader(decoder, &fallback_id, path, fingerprint)
    } else {
        parse_session_jsonl_reader(file, &fallback_id, path, fingerprint)
    }
}

fn synthesize_from_projcache(pc: &ProjcacheFallback, archived: bool) -> Option<CachedSession> {
    let total = pc
        .uncached_input
        .saturating_add(pc.output)
        .saturating_add(pc.cache_read)
        .saturating_add(pc.cache_write);
    if total == 0 {
        return None;
    }
    let ts = pc
        .last_modified_ms
        .or(pc.created_at_ms)
        .unwrap_or_else(|| Utc::now().timestamp_millis());
    let title = if !pc.title.is_empty() {
        pc.title.clone()
    } else if !pc.preview.is_empty() {
        truncate_chars(&pc.preview, 48)
    } else {
        pc.session_id.clone()
    };
    Some(CachedSession {
        session_id: pc.session_id.clone(),
        source_path: String::new(),
        fingerprint: FileFingerprint::default(),
        title,
        preview: truncate_chars(&pc.preview, 160),
        cwd: pc.cwd.clone(),
        agent_preset: pc.agent_preset.clone(),
        delegation_depth: 0,
        created_at_ms: pc.created_at_ms,
        last_modified_ms: ts,
        turn_count: pc.turns.max(1),
        tool_call_count: 0,
        archived,
        deleted: false,
        steps: vec![CachedStep {
            seq: 0,
            turn: 1,
            step: 1,
            ts,
            p: if pc.provider.is_empty() {
                "unknown".to_string()
            } else {
                pc.provider.clone()
            },
            m: if pc.model.is_empty() {
                "unknown".to_string()
            } else {
                pc.model.clone()
            },
            mid: String::new(),
            i: pc.uncached_input,
            o: pc.output,
            r: 0,
            cr: pc.cache_read,
            cw: pc.cache_write,
            ttft: pc.ttft_ms,
            dms: pc.decode_ms,
        }],
    })
}

fn run_scan_with_cache(
    dsh_dir: &Path,
    storage_dir: &Path,
    cache: &mut HashMap<String, CachedSession>,
    cache_loaded: &mut bool,
    rebuild: bool,
) -> ScanResult {
    let started = Instant::now();
    let data_dir_str = dsh_dir.to_string_lossy().to_string();
    let data_dir_exists = dsh_dir.is_dir();

    if !*cache_loaded {
        *cache = load_persisted_cache(storage_dir, &data_dir_str);
        *cache_loaded = true;
    }

    let workspace_meta = if data_dir_exists {
        read_workspace_meta_index(dsh_dir)
    } else {
        WorkspaceMetaIndex::default()
    };
    let projcache = if data_dir_exists {
        read_projcache_map(dsh_dir)
    } else {
        HashMap::new()
    };
    let live_files = if data_dir_exists {
        discover_session_files(dsh_dir)
    } else {
        Vec::new()
    };

    let mut live_ids: HashSet<String> = HashSet::new();
    let mut cache_hits = 0usize;
    let mut cache_misses = 0usize;
    let mut warnings = Vec::new();
    let mut cache_dirty = false;

    for path in &live_files {
        let Some(fp) = file_fingerprint(path) else {
            continue;
        };
        let fallback_id = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let path_str = path.to_string_lossy().to_string();

        // Check fingerprint cache hit when not rebuilding
        let existing_key = if !fallback_id.is_empty() && cache.contains_key(&fallback_id) {
            Some(fallback_id.clone())
        } else {
            cache
                .iter()
                .find(|(_, v)| v.source_path == path_str)
                .map(|(k, _)| k.clone())
        };

        if !rebuild {
            if let Some(key) = existing_key {
                if let Some(entry) = cache.get_mut(&key) {
                    if entry.fingerprint == fp && entry.source_path == path_str {
                        cache_hits += 1;
                        let is_archived = workspace_meta.archived_session_ids.contains(&entry.session_id);
                        if entry.deleted || entry.archived != is_archived {
                            entry.deleted = false;
                            entry.archived = is_archived;
                            cache_dirty = true;
                        }
                        if entry.cwd.is_empty() {
                            if let Some(ws_path) =
                                workspace_meta.session_workspace_paths.get(&entry.session_id)
                            {
                                entry.cwd = ws_path.clone();
                                cache_dirty = true;
                            }
                        }
                        if let Some(pc) = projcache.get(&entry.session_id) {
                            if entry.title.is_empty() && !pc.title.is_empty() {
                                entry.title = pc.title.clone();
                                cache_dirty = true;
                            }
                            if entry.cwd.is_empty() && !pc.cwd.is_empty() {
                                entry.cwd = pc.cwd.clone();
                                cache_dirty = true;
                            }
                        }
                        live_ids.insert(entry.session_id.clone());
                        continue;
                    }
                }
            }
        }

        cache_misses += 1;
        match parse_session_file(path, fp) {
            Ok(mut parsed) => {
                parsed.deleted = false;
                parsed.archived = workspace_meta.archived_session_ids.contains(&parsed.session_id);
                if parsed.cwd.is_empty() {
                    if let Some(ws_path) =
                        workspace_meta.session_workspace_paths.get(&parsed.session_id)
                    {
                        parsed.cwd = ws_path.clone();
                    }
                }
                if let Some(pc) = projcache.get(&parsed.session_id) {
                    if parsed.title.is_empty() && !pc.title.is_empty() {
                        parsed.title = pc.title.clone();
                    }
                    if parsed.preview.is_empty() && !pc.preview.is_empty() {
                        parsed.preview = truncate_chars(&pc.preview, 160);
                    }
                    if parsed.cwd.is_empty() && !pc.cwd.is_empty() {
                        parsed.cwd = pc.cwd.clone();
                    }
                    if parsed.agent_preset.is_empty() && !pc.agent_preset.is_empty() {
                        parsed.agent_preset = pc.agent_preset.clone();
                    }
                }
                let sid = parsed.session_id.clone();
                live_ids.insert(sid.clone());
                cache.insert(sid, parsed);
                cache_dirty = true;
            }
            Err(err) => {
                warnings.push(err);
            }
        }
    }

    // Companion fallback: if a session exists in projcache with usage but has no raw .zstd file
    // and isn't already cached with detailed steps, synthesize a summary record.
    for (sid, pc) in &projcache {
        if live_ids.contains(sid) {
            continue;
        }
        if let Some(existing) = cache.get_mut(sid) {
            if existing.has_meaningful_usage() {
                // Keep detailed cached steps from before deletion, just enrich metadata if missing
                if existing.title.is_empty() && !pc.title.is_empty() {
                    existing.title = pc.title.clone();
                    cache_dirty = true;
                }
                continue;
            }
        }
        let archived = workspace_meta.archived_session_ids.contains(sid);
        if let Some(synth) = synthesize_from_projcache(pc, archived) {
            live_ids.insert(sid.clone());
            cache.insert(sid.clone(), synth);
            cache_dirty = true;
        }
    }

    // Mark sessions no longer present on disk as deleted (preserving their historical token usage!)
    // and prune empty deleted sessions.
    let mut empty_deleted_keys = Vec::new();
    let mut deleted_preserved = 0usize;
    for (sid, entry) in cache.iter_mut() {
        if !live_ids.contains(sid) {
            if entry.has_meaningful_usage() {
                if !entry.deleted {
                    entry.deleted = true;
                    cache_dirty = true;
                }
                deleted_preserved += 1;
            } else {
                empty_deleted_keys.push(sid.clone());
            }
        }
    }
    for k in empty_deleted_keys {
        cache.remove(&k);
        cache_dirty = true;
    }

    if cache_dirty {
        if let Err(err) = save_persisted_cache(storage_dir, &data_dir_str, cache) {
            warnings.push(err);
        }
    }

    let mut sessions: Vec<CachedSession> = cache
        .values()
        .filter(|s| s.has_meaningful_usage())
        .cloned()
        .collect();
    sessions.sort_by(|a, b| b.last_modified_ms.cmp(&a.last_modified_ms));

    ScanResult {
        sessions,
        meta: DeepSeekScanMetadata {
            data_dir: data_dir_str,
            data_dir_exists,
            scanned_at: Utc::now().to_rfc3339(),
            scan_duration_ms: started.elapsed().as_millis() as u64,
            total_session_files: live_files.len(),
            cache_hits,
            cache_misses,
            deleted_sessions_preserved: deleted_preserved,
            warnings,
        },
    }
}

// ---------------------------------------------------------------------------
// Aggregation & Query Engine
// ---------------------------------------------------------------------------

fn ms_to_rfc3339(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

fn ms_to_local_date(ms: i64) -> Option<NaiveDate> {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.with_timezone(&Local).date_naive())
}

fn workspace_display_name(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return "—".to_string();
    }
    Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

fn resolve_date_bounds(
    query: Option<&DeepSeekHarnessQueryRequest>,
    today: NaiveDate,
) -> (Option<NaiveDate>, Option<NaiveDate>) {
    let Some(q) = query else {
        return (None, None);
    };
    let parsed_start = q
        .start_date
        .as_deref()
        .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok());
    let parsed_end = q
        .end_date
        .as_deref()
        .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok());
    if parsed_start.is_some() || parsed_end.is_some() {
        return (parsed_start, parsed_end);
    }
    match q.preset.unwrap_or(DatePreset::Days30) {
        DatePreset::Today => (Some(today), Some(today)),
        DatePreset::Days7 => (Some(today - chrono::Duration::days(6)), Some(today)),
        DatePreset::Days30 => (Some(today - chrono::Duration::days(29)), Some(today)),
        DatePreset::Month => (today.with_day(1), Some(today)),
        DatePreset::All | DatePreset::Custom => (None, None),
    }
}

#[derive(Default)]
struct SpeedAcc {
    ttft_sum: u64,
    ttft_count: u64,
    decode_tokens: u64,
    decode_ms: u64,
}

impl SpeedAcc {
    fn push(&mut self, step: &CachedStep) {
        if let Some(ttft) = step.ttft {
            self.ttft_sum = self.ttft_sum.saturating_add(ttft);
            self.ttft_count += 1;
        }
        if let Some(dms) = step.dms {
            let out = step.raw_output_tokens();
            if dms > 0 && out > 0 {
                self.decode_ms = self.decode_ms.saturating_add(dms);
                self.decode_tokens = self.decode_tokens.saturating_add(out);
            }
        }
    }

    fn avg_ttft_ms(&self) -> Option<f64> {
        if self.ttft_count == 0 {
            None
        } else {
            Some((self.ttft_sum as f64) / (self.ttft_count as f64))
        }
    }

    fn avg_decode_tps(&self) -> Option<f64> {
        if self.decode_ms == 0 || self.decode_tokens == 0 {
            None
        } else {
            Some((self.decode_tokens as f64) * 1000.0 / (self.decode_ms as f64))
        }
    }
}

fn bucket_key_and_label(date: NaiveDate, granularity: TimeGranularity) -> (String, String, String, String) {
    match granularity {
        TimeGranularity::Day => {
            let key = date.format("%Y-%m-%d").to_string();
            let label = date.format("%m-%d").to_string();
            (key.clone(), label, key.clone(), key)
        }
        TimeGranularity::Week => {
            let weekday_offset = date.weekday().num_days_from_monday() as i64;
            let start = date - chrono::Duration::days(weekday_offset);
            let end = start + chrono::Duration::days(6);
            let key = start.format("%Y-W%V").to_string();
            let label = format!("{}~{}", start.format("%m/%d"), end.format("%m/%d"));
            (
                key,
                label,
                start.format("%Y-%m-%d").to_string(),
                end.format("%Y-%m-%d").to_string(),
            )
        }
        TimeGranularity::Month => {
            let start = date.with_day(1).unwrap_or(date);
            let key = date.format("%Y-%m").to_string();
            let label = key.clone();
            let end_str = date.format("%Y-%m-%d").to_string();
            (key, label, start.format("%Y-%m-%d").to_string(), end_str)
        }
    }
}

fn build_session_summary(
    session: &CachedSession,
    steps: &[&CachedStep],
) -> DeepSeekSessionSummaryItem {
    let mut exact = ExactTokenTotals::default();
    let mut speed = SpeedAcc::default();
    let mut model_tokens: HashMap<String, u64> = HashMap::new();
    let mut provider_tokens: HashMap<String, u64> = HashMap::new();
    let mut turns: HashSet<u32> = HashSet::new();
    let mut last_ts = session.last_modified_ms;

    for st in steps {
        let e = st.exact();
        exact.add_assign(&e);
        speed.push(st);
        *model_tokens.entry(st.m.clone()).or_insert(0) += e.total_tokens;
        *provider_tokens.entry(st.p.clone()).or_insert(0) += e.total_tokens;
        if st.turn > 0 {
            turns.insert(st.turn);
        }
        if st.ts > last_ts {
            last_ts = st.ts;
        }
    }

    let mut models_vec: Vec<(String, u64)> = model_tokens.into_iter().collect();
    models_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let primary_model = models_vec
        .first()
        .map(|(m, _)| m.clone())
        .unwrap_or_else(|| "—".to_string());
    let models: Vec<String> = models_vec.into_iter().map(|(m, _)| m).collect();

    let mut providers_vec: Vec<(String, u64)> = provider_tokens.into_iter().collect();
    providers_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let primary_provider = providers_vec
        .first()
        .map(|(p, _)| p.clone())
        .unwrap_or_else(|| "—".to_string());
    let providers: Vec<String> = providers_vec.into_iter().map(|(p, _)| p).collect();

    let title = if !session.title.is_empty() {
        session.title.clone()
    } else if !session.preview.is_empty() {
        truncate_chars(&session.preview, 48)
    } else {
        session.session_id.clone()
    };

    DeepSeekSessionSummaryItem {
        session_id: session.session_id.clone(),
        title,
        preview: session.preview.clone(),
        status: session.status().to_string(),
        agent_preset: session.agent_preset.clone(),
        delegation_depth: session.delegation_depth,
        workspace_path: session.cwd.clone(),
        workspace_name: workspace_display_name(&session.cwd),
        created_at: session.created_at_ms.map(ms_to_rfc3339),
        last_modified_time: ms_to_rfc3339(last_ts),
        turn_count: if turns.is_empty() {
            session.turn_count
        } else {
            turns.len()
        },
        step_count: steps.len(),
        tool_call_count: session.tool_call_count,
        primary_model,
        primary_provider,
        models,
        providers,
        exact,
        avg_ttft_ms: speed.avg_ttft_ms(),
        avg_decode_tps: speed.avg_decode_tps(),
    }
}

fn aggregate_bundle(
    scan: &ScanResult,
    settings: DeepSeekHarnessUsageSettings,
    query: Option<&DeepSeekHarnessQueryRequest>,
) -> DeepSeekHarnessBundleResponse {
    let today = Local::now().date_naive();
    let (start_date, end_date) = resolve_date_bounds(query, today);
    let granularity = query
        .and_then(|q| q.granularity)
        .unwrap_or(TimeGranularity::Day);
    let model_filter = query
        .and_then(|q| q.model.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let provider_filter = query
        .and_then(|q| q.provider.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let workspace_filter = query
        .and_then(|q| q.workspace.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let search_filter = query
        .and_then(|q| q.search.as_deref())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    // Build filter catalog options from ALL scanned sessions so dropdowns remain populated
    let mut catalog_models: HashMap<String, usize> = HashMap::new();
    let mut catalog_providers: HashMap<String, usize> = HashMap::new();
    let mut catalog_workspaces: HashMap<String, usize> = HashMap::new();
    for s in &scan.sessions {
        let mut s_models = HashSet::new();
        let mut s_providers = HashSet::new();
        for st in &s.steps {
            s_models.insert(st.m.clone());
            s_providers.insert(st.p.clone());
        }
        for m in s_models {
            *catalog_models.entry(m).or_insert(0) += 1;
        }
        for p in s_providers {
            *catalog_providers.entry(p).or_insert(0) += 1;
        }
        if !s.cwd.is_empty() {
            *catalog_workspaces.entry(s.cwd.clone()).or_insert(0) += 1;
        }
    }

    let mut model_opts: Vec<DeepSeekCatalogOption> = catalog_models
        .into_iter()
        .map(|(m, count)| DeepSeekCatalogOption {
            value: m.clone(),
            label: m,
            sublabel: None,
            count,
        })
        .collect();
    model_opts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));

    let mut provider_opts: Vec<DeepSeekCatalogOption> = catalog_providers
        .into_iter()
        .map(|(p, count)| DeepSeekCatalogOption {
            value: p.clone(),
            label: p,
            sublabel: None,
            count,
        })
        .collect();
    provider_opts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));

    let mut workspace_opts: Vec<DeepSeekCatalogOption> = catalog_workspaces
        .into_iter()
        .map(|(w, count)| DeepSeekCatalogOption {
            value: w.clone(),
            label: workspace_display_name(&w),
            sublabel: Some(w),
            count,
        })
        .collect();
    workspace_opts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));

    // Build heatmap over ALL time (respecting model/provider/workspace filters, NOT clipped by preset)
    // so clicking any historical date cell on the heatmap works smoothly!
    struct HeatAcc {
        exact: ExactTokenTotals,
        steps: usize,
        sessions: HashSet<String>,
    }
    let mut heat_map: BTreeMap<NaiveDate, HeatAcc> = BTreeMap::new();

    // Filtered aggregations
    let mut kpi = DeepSeekHarnessKpi::default();
    let mut kpi_speed = SpeedAcc::default();

    struct ModelAcc {
        providers: HashSet<String>,
        sessions: HashSet<String>,
        step_count: usize,
        exact: ExactTokenTotals,
        speed: SpeedAcc,
    }
    let mut by_model_map: HashMap<String, ModelAcc> = HashMap::new();

    struct ProviderAcc {
        models: HashSet<String>,
        sessions: HashSet<String>,
        step_count: usize,
        exact: ExactTokenTotals,
        speed: SpeedAcc,
    }
    let mut by_provider_map: HashMap<String, ProviderAcc> = HashMap::new();

    struct WorkspaceAcc {
        sessions: HashSet<String>,
        step_count: usize,
        exact: ExactTokenTotals,
        last_active_ms: i64,
    }
    let mut by_workspace_map: HashMap<String, WorkspaceAcc> = HashMap::new();

    struct TrendAcc {
        label: String,
        start_date: String,
        end_date: String,
        step_count: usize,
        sessions: HashSet<String>,
        exact: ExactTokenTotals,
    }
    let mut trend_map: BTreeMap<String, TrendAcc> = BTreeMap::new();

    let mut session_items: Vec<DeepSeekSessionSummaryItem> = Vec::new();

    for session in &scan.sessions {
        if let Some(ws) = workspace_filter {
            if session.cwd != ws {
                continue;
            }
        }
        if let Some(ref needle) = search_filter {
            let matches_meta = session.title.to_lowercase().contains(needle)
                || session.preview.to_lowercase().contains(needle)
                || session.session_id.to_lowercase().contains(needle)
                || session.cwd.to_lowercase().contains(needle)
                || session
                    .steps
                    .iter()
                    .any(|st| st.m.to_lowercase().contains(needle) || st.p.to_lowercase().contains(needle));
            if !matches_meta {
                continue;
            }
        }

        let mut matched_steps: Vec<&CachedStep> = Vec::new();

        for step in &session.steps {
            if let Some(mf) = model_filter {
                if step.m != mf {
                    continue;
                }
            }
            if let Some(pf) = provider_filter {
                if step.p != pf {
                    continue;
                }
            }

            let step_date = ms_to_local_date(step.ts);

            // Populate heatmap (unclipped by date preset)
            if let Some(d) = step_date {
                let h = heat_map.entry(d).or_insert_with(|| HeatAcc {
                    exact: ExactTokenTotals::default(),
                    steps: 0,
                    sessions: HashSet::new(),
                });
                h.exact.add_assign(&step.exact());
                h.steps += 1;
                h.sessions.insert(session.session_id.clone());
            }

            // Apply date bounds
            if let Some(d) = step_date {
                if let Some(sd) = start_date {
                    if d < sd {
                        continue;
                    }
                }
                if let Some(ed) = end_date {
                    if d > ed {
                        continue;
                    }
                }
            } else if start_date.is_some() || end_date.is_some() {
                continue;
            }

            matched_steps.push(step);

            let e = step.exact();
            kpi.exact.add_assign(&e);
            kpi.total_steps += 1;
            kpi_speed.push(step);

            // By model
            let m_acc = by_model_map.entry(step.m.clone()).or_insert_with(|| ModelAcc {
                providers: HashSet::new(),
                sessions: HashSet::new(),
                step_count: 0,
                exact: ExactTokenTotals::default(),
                speed: SpeedAcc::default(),
            });
            m_acc.providers.insert(step.p.clone());
            m_acc.sessions.insert(session.session_id.clone());
            m_acc.step_count += 1;
            m_acc.exact.add_assign(&e);
            m_acc.speed.push(step);

            // By provider
            let p_acc = by_provider_map
                .entry(step.p.clone())
                .or_insert_with(|| ProviderAcc {
                    models: HashSet::new(),
                    sessions: HashSet::new(),
                    step_count: 0,
                    exact: ExactTokenTotals::default(),
                    speed: SpeedAcc::default(),
                });
            p_acc.models.insert(step.m.clone());
            p_acc.sessions.insert(session.session_id.clone());
            p_acc.step_count += 1;
            p_acc.exact.add_assign(&e);
            p_acc.speed.push(step);

            // By workspace
            let ws_key = if session.cwd.is_empty() {
                "(unknown)".to_string()
            } else {
                session.cwd.clone()
            };
            let w_acc = by_workspace_map
                .entry(ws_key)
                .or_insert_with(|| WorkspaceAcc {
                    sessions: HashSet::new(),
                    step_count: 0,
                    exact: ExactTokenTotals::default(),
                    last_active_ms: 0,
                });
            w_acc.sessions.insert(session.session_id.clone());
            w_acc.step_count += 1;
            w_acc.exact.add_assign(&e);
            if step.ts > w_acc.last_active_ms {
                w_acc.last_active_ms = step.ts;
            }

            // Trend bucket
            if let Some(d) = step_date {
                let (bkey, blabel, bstart, bend) = bucket_key_and_label(d, granularity);
                let t_acc = trend_map.entry(bkey).or_insert_with(|| TrendAcc {
                    label: blabel,
                    start_date: bstart,
                    end_date: bend,
                    step_count: 0,
                    sessions: HashSet::new(),
                    exact: ExactTokenTotals::default(),
                });
                t_acc.step_count += 1;
                t_acc.sessions.insert(session.session_id.clone());
                t_acc.exact.add_assign(&e);
            }
        }

        if matched_steps.is_empty() {
            continue;
        }

        let item = build_session_summary(session, &matched_steps);
        kpi.total_sessions += 1;
        kpi.total_turns += item.turn_count;
        kpi.total_tool_calls += item.tool_call_count;
        match item.status.as_str() {
            "deleted" => kpi.deleted_sessions += 1,
            "archived" => kpi.archived_sessions += 1,
            _ => kpi.active_sessions += 1,
        }
        session_items.push(item);
    }

    let total_input_all = kpi
        .exact
        .input_tokens
        .saturating_add(kpi.exact.cache_read_tokens)
        .saturating_add(kpi.exact.cache_write_tokens);
    kpi.cache_hit_rate_percent = if total_input_all > 0 {
        (kpi.exact.cache_read_tokens as f64) * 100.0 / (total_input_all as f64)
    } else {
        0.0
    };
    kpi.avg_ttft_ms = kpi_speed.avg_ttft_ms();
    kpi.avg_decode_tps = kpi_speed.avg_decode_tps();

    let denom = kpi.exact.total_tokens.max(1) as f64;

    let mut by_model: Vec<DeepSeekModelUsageSummary> = by_model_map
        .into_iter()
        .map(|(model_id, acc)| {
            let mut providers: Vec<String> = acc.providers.into_iter().collect();
            providers.sort();
            DeepSeekModelUsageSummary {
                model_id,
                providers,
                session_count: acc.sessions.len(),
                step_count: acc.step_count,
                share_percent: if kpi.exact.total_tokens > 0 {
                    (acc.exact.total_tokens as f64) * 100.0 / denom
                } else {
                    0.0
                },
                exact: acc.exact,
                avg_ttft_ms: acc.speed.avg_ttft_ms(),
                avg_decode_tps: acc.speed.avg_decode_tps(),
            }
        })
        .collect();
    by_model.sort_by(|a, b| {
        b.exact
            .total_tokens
            .cmp(&a.exact.total_tokens)
            .then_with(|| a.model_id.cmp(&b.model_id))
    });

    let mut by_provider: Vec<DeepSeekProviderUsageSummary> = by_provider_map
        .into_iter()
        .map(|(provider, acc)| {
            let mut models: Vec<String> = acc.models.into_iter().collect();
            models.sort();
            DeepSeekProviderUsageSummary {
                provider,
                models,
                session_count: acc.sessions.len(),
                step_count: acc.step_count,
                share_percent: if kpi.exact.total_tokens > 0 {
                    (acc.exact.total_tokens as f64) * 100.0 / denom
                } else {
                    0.0
                },
                exact: acc.exact,
                avg_ttft_ms: acc.speed.avg_ttft_ms(),
                avg_decode_tps: acc.speed.avg_decode_tps(),
            }
        })
        .collect();
    by_provider.sort_by(|a, b| {
        b.exact
            .total_tokens
            .cmp(&a.exact.total_tokens)
            .then_with(|| a.provider.cmp(&b.provider))
    });

    let mut by_workspace: Vec<DeepSeekWorkspaceUsageSummary> = by_workspace_map
        .into_iter()
        .map(|(ws_key, acc)| {
            let ws_path = if ws_key == "(unknown)" {
                String::new()
            } else {
                ws_key.clone()
            };
            DeepSeekWorkspaceUsageSummary {
                workspace_key: ws_key,
                workspace_name: workspace_display_name(&ws_path),
                workspace_path: ws_path,
                session_count: acc.sessions.len(),
                step_count: acc.step_count,
                share_percent: if kpi.exact.total_tokens > 0 {
                    (acc.exact.total_tokens as f64) * 100.0 / denom
                } else {
                    0.0
                },
                exact: acc.exact,
                last_active_time: if acc.last_active_ms > 0 {
                    Some(ms_to_rfc3339(acc.last_active_ms))
                } else {
                    None
                },
            }
        })
        .collect();
    by_workspace.sort_by(|a, b| {
        b.exact
            .total_tokens
            .cmp(&a.exact.total_tokens)
            .then_with(|| a.workspace_name.cmp(&b.workspace_name))
    });

    let trend: Vec<TimeBucketPoint> = trend_map
        .into_iter()
        .map(|(bucket_key, acc)| TimeBucketPoint {
            bucket_key,
            label: acc.label,
            start_date: acc.start_date,
            end_date: acc.end_date,
            turn_count: acc.step_count,
            conversation_count: acc.sessions.len(),
            exact: acc.exact,
            estimated_total_tokens: 0,
            estimated_cost_usd: 0.0,
        })
        .collect();

    // Heatmap levels 0..=4 relative to peak day
    let max_day_tokens = heat_map
        .values()
        .map(|h| h.exact.total_tokens)
        .max()
        .unwrap_or(0);
    let heatmap: Vec<HeatmapDayPoint> = heat_map
        .into_iter()
        .map(|(date, h)| {
            let level = if h.exact.total_tokens == 0 || max_day_tokens == 0 {
                0
            } else {
                let ratio = (h.exact.total_tokens as f64) / (max_day_tokens as f64);
                if ratio >= 0.75 {
                    4
                } else if ratio >= 0.45 {
                    3
                } else if ratio >= 0.15 {
                    2
                } else {
                    1
                }
            };
            HeatmapDayPoint {
                date: date.format("%Y-%m-%d").to_string(),
                total_tokens: h.exact.total_tokens,
                input_tokens: h.exact.input_tokens,
                output_tokens: h.exact.output_tokens,
                thinking_tokens: h.exact.thinking_tokens,
                cache_tokens: h
                    .exact
                    .cache_read_tokens
                    .saturating_add(h.exact.cache_write_tokens),
                turn_count: h.steps,
                conversation_count: h.sessions.len(),
                estimated_cost_usd: 0.0,
                level,
            }
        })
        .collect();

    // Sort & paginate session list
    let sort_by = query
        .and_then(|q| q.sort_by.as_deref())
        .unwrap_or("lastModifiedTime");
    let asc = query
        .and_then(|q| q.sort_order.as_deref())
        .map(|s| s.eq_ignore_ascii_case("asc"))
        .unwrap_or(false);

    session_items.sort_by(|a, b| {
        let ord = match sort_by {
            "totalTokens" => a.exact.total_tokens.cmp(&b.exact.total_tokens),
            "inputTokens" => a.exact.input_tokens.cmp(&b.exact.input_tokens),
            "outputTokens" => a.exact.output_tokens.cmp(&b.exact.output_tokens),
            "thinkingTokens" => a.exact.thinking_tokens.cmp(&b.exact.thinking_tokens),
            "cacheReadTokens" => a.exact.cache_read_tokens.cmp(&b.exact.cache_read_tokens),
            "stepCount" => a.step_count.cmp(&b.step_count),
            "turnCount" => a.turn_count.cmp(&b.turn_count),
            "title" => a.title.cmp(&b.title),
            "model" => a.primary_model.cmp(&b.primary_model),
            "provider" => a.primary_provider.cmp(&b.primary_provider),
            "workspace" => a.workspace_name.cmp(&b.workspace_name),
            _ => a.last_modified_time.cmp(&b.last_modified_time),
        };
        if asc {
            ord
        } else {
            ord.reverse()
        }
    });

    let total = session_items.len();
    let page_size = query.and_then(|q| q.page_size).unwrap_or(50).clamp(1, 500);
    let total_pages = total.div_ceil(page_size).max(1);
    let page = query.and_then(|q| q.page).unwrap_or(1).clamp(1, total_pages);
    let start_idx = (page - 1) * page_size;
    let items = session_items
        .into_iter()
        .skip(start_idx)
        .take(page_size)
        .collect();

    DeepSeekHarnessBundleResponse {
        summary: DeepSeekUsageSummaryResponse {
            kpi,
            by_model,
            by_provider,
            by_workspace,
            trend,
            heatmap,
            filter_options: DeepSeekFilterOptions {
                models: model_opts,
                providers: provider_opts,
                workspaces: workspace_opts,
            },
            scan: scan.meta.clone(),
        },
        sessions: DeepSeekSessionListResponse {
            items,
            total,
            page,
            page_size,
            total_pages,
        },
        settings,
    }
}

fn build_session_detail(session: &CachedSession) -> DeepSeekSessionDetailResponse {
    let step_refs: Vec<&CachedStep> = session.steps.iter().collect();
    let summary = build_session_summary(session, &step_refs);
    let total_denom = summary.exact.total_tokens.max(1) as f64;

    let mut by_model_map: HashMap<String, (HashSet<String>, usize, ExactTokenTotals, SpeedAcc)> =
        HashMap::new();
    let mut by_provider_map: HashMap<String, (HashSet<String>, usize, ExactTokenTotals, SpeedAcc)> =
        HashMap::new();

    let mut steps = Vec::with_capacity(session.steps.len());
    for st in &session.steps {
        let e = st.exact();
        let me = by_model_map.entry(st.m.clone()).or_default();
        me.0.insert(st.p.clone());
        me.1 += 1;
        me.2.add_assign(&e);
        me.3.push(st);

        let pe = by_provider_map.entry(st.p.clone()).or_default();
        pe.0.insert(st.m.clone());
        pe.1 += 1;
        pe.2.add_assign(&e);
        pe.3.push(st);

        steps.push(DeepSeekStepRecord {
            seq: st.seq,
            turn: st.turn,
            step: st.step,
            timestamp: if st.ts > 0 {
                Some(ms_to_rfc3339(st.ts))
            } else {
                None
            },
            provider: st.p.clone(),
            model: st.m.clone(),
            message_id: st.mid.clone(),
            exact: e,
            ttft_ms: st.ttft,
            decode_ms: st.dms,
            decode_tps: st.decode_tps(),
        });
    }

    let mut by_model: Vec<DeepSeekModelUsageSummary> = by_model_map
        .into_iter()
        .map(|(model_id, (provs, count, exact, speed))| {
            let mut providers: Vec<String> = provs.into_iter().collect();
            providers.sort();
            DeepSeekModelUsageSummary {
                model_id,
                providers,
                session_count: 1,
                step_count: count,
                share_percent: if summary.exact.total_tokens > 0 {
                    (exact.total_tokens as f64) * 100.0 / total_denom
                } else {
                    0.0
                },
                exact,
                avg_ttft_ms: speed.avg_ttft_ms(),
                avg_decode_tps: speed.avg_decode_tps(),
            }
        })
        .collect();
    by_model.sort_by(|a, b| b.exact.total_tokens.cmp(&a.exact.total_tokens));

    let mut by_provider: Vec<DeepSeekProviderUsageSummary> = by_provider_map
        .into_iter()
        .map(|(provider, (mods, count, exact, speed))| {
            let mut models: Vec<String> = mods.into_iter().collect();
            models.sort();
            DeepSeekProviderUsageSummary {
                provider,
                models,
                session_count: 1,
                step_count: count,
                share_percent: if summary.exact.total_tokens > 0 {
                    (exact.total_tokens as f64) * 100.0 / total_denom
                } else {
                    0.0
                },
                exact,
                avg_ttft_ms: speed.avg_ttft_ms(),
                avg_decode_tps: speed.avg_decode_tps(),
            }
        })
        .collect();
    by_provider.sort_by(|a, b| b.exact.total_tokens.cmp(&a.exact.total_tokens));

    DeepSeekSessionDetailResponse {
        summary,
        by_model,
        by_provider,
        steps,
    }
}

// ---------------------------------------------------------------------------
// Public Entry Points
// ---------------------------------------------------------------------------

fn read_snapshot_if_matching(storage_dir: &Path) -> Option<SnapshotEntry> {
    let guard = snapshot_lock().read().ok()?;
    let entry = guard.as_ref()?;
    if entry.storage_dir == storage_dir {
        Some(entry.clone())
    } else {
        None
    }
}

fn ensure_synced_scan(
    storage_dir: &Path,
    custom_data_dir: Option<&str>,
    rebuild: bool,
) -> Result<Arc<ScanResult>, String> {
    let clean_custom = sanitize_custom_dir(custom_data_dir);
    if !rebuild {
        if let Some(snap) = read_snapshot_if_matching(storage_dir) {
            if snap.custom_data_dir == clean_custom
                && snap.completed_at.elapsed() <= RECENT_SCAN_REUSE_WINDOW
            {
                return Ok(snap.scan);
            }
        }
    }

    let mut coord = coordinator_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    // Double-check after acquiring coordinator lock
    if !rebuild {
        if let Some(snap) = read_snapshot_if_matching(storage_dir) {
            if snap.custom_data_dir == clean_custom
                && snap.completed_at.elapsed() <= RECENT_SCAN_REUSE_WINDOW
            {
                return Ok(snap.scan);
            }
        }
    }

    let needs_reset = match coord.as_ref() {
        Some(st) => st.storage_dir != storage_dir || st.custom_data_dir != clean_custom,
        None => true,
    };
    if needs_reset {
        *coord = Some(ScannerState {
            storage_dir: storage_dir.to_path_buf(),
            custom_data_dir: clean_custom.clone(),
            cache: HashMap::new(),
            cache_loaded: false,
        });
    }

    let state = coord.as_mut().expect("ScannerState initialized");
    let effective_dir = clean_custom
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(get_default_dsh_data_dir);

    let result = Arc::new(run_scan_with_cache(
        &effective_dir,
        storage_dir,
        &mut state.cache,
        &mut state.cache_loaded,
        rebuild,
    ));

    if let Ok(mut snap_guard) = snapshot_lock().write() {
        *snap_guard = Some(SnapshotEntry {
            storage_dir: storage_dir.to_path_buf(),
            custom_data_dir: clean_custom,
            completed_at: Instant::now(),
            scan: result.clone(),
        });
    }
    Ok(result)
}

pub fn query_usage(
    query: Option<DeepSeekHarnessQueryRequest>,
) -> Result<DeepSeekHarnessBundleResponse, String> {
    let storage_dir = resolve_storage_dir()?;
    let persisted = read_persisted_settings(&storage_dir);
    let settings = build_settings_snapshot(persisted.custom_data_dir.as_deref());

    if let Some(snap) = read_snapshot_if_matching(&storage_dir) {
        if snap.custom_data_dir == settings.custom_data_dir {
            return Ok(aggregate_bundle(&snap.scan, settings, query.as_ref()));
        }
    }

    let scan = ensure_synced_scan(&storage_dir, settings.custom_data_dir.as_deref(), false)?;
    Ok(aggregate_bundle(&scan, settings, query.as_ref()))
}

pub fn sync_usage(
    rebuild: bool,
    query: Option<DeepSeekHarnessQueryRequest>,
) -> Result<DeepSeekHarnessBundleResponse, String> {
    let storage_dir = resolve_storage_dir()?;
    let persisted = read_persisted_settings(&storage_dir);
    let settings = build_settings_snapshot(persisted.custom_data_dir.as_deref());
    let scan = ensure_synced_scan(&storage_dir, settings.custom_data_dir.as_deref(), rebuild)?;
    Ok(aggregate_bundle(&scan, settings, query.as_ref()))
}

pub fn sync_usage_background() {
    if !crate::modules::tray_layout::is_platform_enabled("deepseek_harness") {
        return;
    }
    let Ok(storage_dir) = resolve_storage_dir() else {
        return;
    };
    let persisted = read_persisted_settings(&storage_dir);
    let _ = ensure_synced_scan(&storage_dir, persisted.custom_data_dir.as_deref(), false);
}

pub fn get_session_detail(session_id: &str) -> Result<DeepSeekSessionDetailResponse, String> {
    let storage_dir = resolve_storage_dir()?;
    let persisted = read_persisted_settings(&storage_dir);
    let scan = if let Some(snap) = read_snapshot_if_matching(&storage_dir) {
        if snap.custom_data_dir == sanitize_custom_dir(persisted.custom_data_dir.as_deref()) {
            snap.scan
        } else {
            ensure_synced_scan(&storage_dir, persisted.custom_data_dir.as_deref(), false)?
        }
    } else {
        ensure_synced_scan(&storage_dir, persisted.custom_data_dir.as_deref(), false)?
    };

    let session = scan
        .sessions
        .iter()
        .find(|s| s.session_id == session_id)
        .ok_or_else(|| format!("DeepSeek Harness session not found: {session_id}"))?;
    Ok(build_session_detail(session))
}

pub fn get_settings() -> Result<DeepSeekHarnessUsageSettings, String> {
    let storage_dir = resolve_storage_dir()?;
    let persisted = read_persisted_settings(&storage_dir);
    Ok(build_settings_snapshot(persisted.custom_data_dir.as_deref()))
}

pub fn set_custom_data_dir(
    custom_dir: Option<String>,
    query: Option<DeepSeekHarnessQueryRequest>,
) -> Result<DeepSeekHarnessBundleResponse, String> {
    let storage_dir = resolve_storage_dir()?;
    let clean = sanitize_custom_dir(custom_dir.as_deref());
    if let Some(ref dir) = clean {
        let p = Path::new(dir);
        if !p.exists() || !p.is_dir() {
            return Err(format!("Selected directory does not exist: {dir}"));
        }
    }
    write_persisted_settings(
        &storage_dir,
        &PersistedSettings {
            custom_data_dir: clean.clone(),
        },
    )?;

    if let Ok(mut snap) = snapshot_lock().write() {
        *snap = None;
    }

    let settings = build_settings_snapshot(clean.as_deref());
    let scan = ensure_synced_scan(&storage_dir, clean.as_deref(), true)?;
    Ok(aggregate_bundle(&scan, settings, query.as_ref()))
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write_zstd_jsonl(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let f = File::create(path).unwrap();
        let mut enc = zstd::stream::write::Encoder::new(f, 3).unwrap();
        enc.write_all(content.as_bytes()).unwrap();
        enc.finish().unwrap();
    }

    fn sample_session_jsonl(session_id: &str, title: &str, ts_ms: i64) -> String {
        format!(
            "\u{feff}{{\"type\":\"session\",\"version\":4,\"id\":\"{session_id}\",\"createdAt\":{ts_ms},\"cwd\":\"D:\\\\work\\\\demo\",\"delegationDepth\":0,\"agentPreset\":\"cordis\"}}\n\
{{\"type\":\"session/title\",\"seq\":1,\"time\":{t1},\"data\":{{\"title\":\"{title}\"}}}}\n\
{{\"type\":\"user/message\",\"seq\":2,\"time\":{t1},\"data\":{{\"source\":{{\"kind\":\"user\"}},\"content\":[{{\"type\":\"text\",\"text\":\"Hello DeepSeek Harness\"}}]}}}}\n\
{{\"type\":\"step/start\",\"seq\":3,\"time\":{t1},\"data\":{{\"turn\":1,\"step\":1}}}}\n\
{{\"type\":\"tool/call\",\"seq\":4,\"time\":{t2},\"data\":{{\"turn\":1,\"step\":1,\"name\":\"web_search\"}}}}\n\
{{\"type\":\"assistant/message\",\"seq\":5,\"time\":{t3},\"data\":{{\"turn\":1,\"step\":1,\"message\":{{\"role\":\"assistant\",\"id\":\"msg-1\",\"source\":{{\"kind\":\"model\",\"provider\":\"deepseek-account\",\"model\":\"deepseek-flash\"}}}},\"usage\":{{\"inputTokens\":2881,\"outputTokens\":113,\"totalTokens\":11506,\"cacheReadTokens\":8512,\"reasoningTokens\":99}},\"stream\":[{{\"type\":\"chunk\",\"time\":{t2},\"chunk\":{{\"type\":\"block-start\",\"index\":0,\"blockType\":\"reasoning\"}}}},{{\"type\":\"chunk\",\"time\":{t3},\"chunk\":{{\"type\":\"usage\"}}}}]}}}}\n",
            t1 = ts_ms + 1000,
            t2 = ts_ms + 2500,
            t3 = ts_ms + 4500,
        )
    }

    #[test]
    fn parses_zstd_session_with_exact_token_separation_and_speed() {
        let tmp = TempDir::new().unwrap();
        let dsh = tmp.path().join("dsh");
        let storage = tmp.path().join("storage");
        let session_path = dsh
            .join("sessions")
            .join("--demo--")
            .join("session-aaa")
            .join("session.v4.jsonl.zstd");

        let now_ms = Utc::now().timestamp_millis() - 10_000;
        write_zstd_jsonl(
            &session_path,
            &sample_session_jsonl("session-aaa", "Test Session", now_ms),
        );

        let mut cache = HashMap::new();
        let mut loaded = false;
        let scan = run_scan_with_cache(&dsh, &storage, &mut cache, &mut loaded, false);

        assert_eq!(scan.sessions.len(), 1);
        let s = &scan.sessions[0];
        assert_eq!(s.session_id, "session-aaa");
        assert_eq!(s.title, "Test Session");
        assert_eq!(s.cwd, r"D:\work\demo");
        assert_eq!(s.tool_call_count, 1);
        assert_eq!(s.steps.len(), 1);

        let st = &s.steps[0];
        let exact = st.exact();
        assert_eq!(exact.input_tokens, 2881);
        assert_eq!(exact.cache_read_tokens, 8512);
        assert_eq!(exact.thinking_tokens, 99);
        assert_eq!(exact.output_tokens, 14); // 113 - 99
        assert_eq!(exact.total_tokens, 11506); // exact match, zero double counting
        assert_eq!(st.ttft, Some(1500));
        assert_eq!(st.dms, Some(2000));
    }

    #[test]
    fn preserves_deleted_sessions_across_incremental_and_rebuild_scans() {
        let tmp = TempDir::new().unwrap();
        let dsh = tmp.path().join("dsh");
        let storage = tmp.path().join("storage");
        let session_path = dsh
            .join("sessions")
            .join("--demo--")
            .join("session-del")
            .join("session.v4.jsonl.zstd");

        let now_ms = Utc::now().timestamp_millis() - 10_000;
        write_zstd_jsonl(
            &session_path,
            &sample_session_jsonl("session-del", "Will Be Deleted", now_ms),
        );

        // Initial scan caches session-del to disk
        let mut cache = HashMap::new();
        let mut loaded = false;
        let first = run_scan_with_cache(&dsh, &storage, &mut cache, &mut loaded, false);
        assert_eq!(first.sessions.len(), 1);
        assert!(!first.sessions[0].deleted);

        // User deletes the session file in DeepSeek Harness
        fs::remove_file(&session_path).unwrap();

        // Fresh process reload + incremental scan must preserve it as deleted
        let mut cache2 = HashMap::new();
        let mut loaded2 = false;
        let second = run_scan_with_cache(&dsh, &storage, &mut cache2, &mut loaded2, false);
        assert_eq!(second.sessions.len(), 1);
        assert!(second.sessions[0].deleted);
        assert_eq!(second.meta.deleted_sessions_preserved, 1);
        assert_eq!(second.sessions[0].steps[0].exact().total_tokens, 11506);

        // Full rebuild scan must STILL preserve deleted session!
        let third = run_scan_with_cache(&dsh, &storage, &mut cache2, &mut loaded2, true);
        assert_eq!(third.sessions.len(), 1);
        assert!(third.sessions[0].deleted);
        assert_eq!(third.sessions[0].steps[0].exact().total_tokens, 11506);
    }

    #[test]
    fn aggregates_kpi_models_providers_trend_and_detail() {
        let tmp = TempDir::new().unwrap();
        let dsh = tmp.path().join("dsh");
        let storage = tmp.path().join("storage");
        let session_path = dsh
            .join("sessions")
            .join("--demo--")
            .join("session-agg")
            .join("session.v4.jsonl.zstd");

        let now_ms = Utc::now().timestamp_millis() - 10_000;
        write_zstd_jsonl(
            &session_path,
            &sample_session_jsonl("session-agg", "Agg Test", now_ms),
        );

        let mut cache = HashMap::new();
        let mut loaded = false;
        let scan = run_scan_with_cache(&dsh, &storage, &mut cache, &mut loaded, false);
        let settings = build_settings_snapshot(Some(&dsh.to_string_lossy()));
        let bundle = aggregate_bundle(
            &scan,
            settings,
            Some(&DeepSeekHarnessQueryRequest {
                preset: Some(DatePreset::All),
                ..Default::default()
            }),
        );

        assert_eq!(bundle.summary.kpi.total_sessions, 1);
        assert_eq!(bundle.summary.kpi.total_steps, 1);
        assert_eq!(bundle.summary.kpi.exact.total_tokens, 11506);
        assert_eq!(bundle.summary.by_model.len(), 1);
        assert_eq!(bundle.summary.by_model[0].model_id, "deepseek-flash");
        assert_eq!(bundle.summary.by_provider.len(), 1);
        assert_eq!(bundle.summary.by_provider[0].provider, "deepseek-account");
        assert_eq!(bundle.summary.by_workspace.len(), 1);
        assert_eq!(bundle.summary.by_workspace[0].workspace_name, "demo");
        assert_eq!(bundle.summary.trend.len(), 1);
        assert_eq!(bundle.summary.heatmap.len(), 1);

        let detail = build_session_detail(&scan.sessions[0]);
        assert_eq!(detail.steps.len(), 1);
        assert_eq!(detail.steps[0].exact.total_tokens, 11506);
    }
}
