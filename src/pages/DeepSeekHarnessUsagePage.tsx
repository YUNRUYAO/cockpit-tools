import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import {
  confirm as confirmDialog,
  open as openDialog,
} from '@tauri-apps/plugin-dialog';
import {
  Activity,
  ArrowDown,
  ArrowDownToLine,
  ArrowUp,
  ArrowUpFromLine,
  Brain,
  ChevronLeft,
  ChevronRight,
  Database,
  FolderOpen,
  Gauge,
  MessageSquare,
  RefreshCw,
  RotateCcw,
  Search,
  Send,
  Wrench,
  X,
  Zap,
} from 'lucide-react';
import { SingleSelectDropdown, type SingleSelectOption } from '../components/SingleSelectDropdown';
import { AntigravityUsageTrend } from '../components/antigravity/AntigravityUsageTrend';
import { AntigravityActivityHeatmap } from '../components/antigravity/AntigravityActivityHeatmap';
import { DeepSeekHarnessIcon } from '../components/icons/DeepSeekHarnessIcon';
import {
  getDeepSeekHarnessSessionDetail,
  getSavedDeepSeekHarnessRange,
  normalizeDeepSeekHarnessRange,
  peekCachedDeepSeekHarnessUsage,
  queryDeepSeekHarnessUsage,
  setDeepSeekHarnessDataDir,
  setSavedDeepSeekHarnessRange,
  syncDeepSeekHarnessUsage,
} from '../services/deepseekHarnessUsageService';
import type {
  DeepSeekHarnessBundleResponse,
  DeepSeekHarnessQueryRequest,
  DeepSeekHarnessRangePreset,
  DeepSeekSessionDetailResponse,
  DeepSeekSessionSortField,
} from '../types/deepseekHarnessUsage';
import type { SortDirection, TimeGranularity } from '../types/antigravityTokenUsage';
import {
  formatSessionUsageCount,
  formatSessionUsageTokensShort,
} from '../utils/codexSessionUsageFormat';
import '../styles/pages/antigravity-token-usage.css';

function TokenAmount({
  value,
  lang,
  compactDecimals = 1,
}: {
  value: number;
  lang: string;
  compactDecimals?: 1 | 2;
}) {
  const exact = formatSessionUsageCount(value);
  const compact = formatSessionUsageTokensShort(value, lang, compactDecimals);
  return (
    <strong className="ag-token-amount" title={exact}>
      {compact}
    </strong>
  );
}

function sharePct(part: number, total: number): string {
  if (!total || total <= 0) return '0%';
  return `${((part / total) * 100).toFixed(1)}%`;
}

function formatDateTimeShort(iso: string | null | undefined, lang: string): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(lang, {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function formatTtft(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return '—';
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(2)} s`;
}

function formatTps(tps: number | null | undefined): string {
  if (tps == null || !Number.isFinite(tps) || tps <= 0) return '—';
  return `${tps.toFixed(1)} tok/s`;
}

export function DeepSeekHarnessUsagePage() {
  const { t, i18n } = useTranslation();
  const lang = i18n.resolvedLanguage || i18n.language || 'zh-CN';
  const isZh = lang.toLowerCase().startsWith('zh');

  const [range, setRangeState] = useState<DeepSeekHarnessRangePreset>(() =>
    getSavedDeepSeekHarnessRange(),
  );
  const [granularity, setGranularity] = useState<TimeGranularity>('day');
  const [modelFilter, setModelFilter] = useState('');
  const [providerFilter, setProviderFilter] = useState('');
  const [workspaceFilter, setWorkspaceFilter] = useState('');
  const [selectedHeatmapDate, setSelectedHeatmapDate] = useState<string | null>(null);
  const [searchInput, setSearchInput] = useState('');
  const [debouncedSearch, setDebouncedSearch] = useState('');
  const [sortBy, setSortBy] = useState<DeepSeekSessionSortField>('lastModifiedTime');
  const [sortOrder, setSortOrder] = useState<SortDirection>('desc');
  const [page, setPage] = useState(1);
  const pageSize = 30;

  const setRange = useCallback((next: DeepSeekHarnessRangePreset) => {
    setRangeState(next);
    setSavedDeepSeekHarnessRange(next);
  }, []);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      setPage(1);
      setDebouncedSearch(searchInput.trim());
    }, 220);
    return () => window.clearTimeout(timer);
  }, [searchInput]);

  const query = useMemo<DeepSeekHarnessQueryRequest>(
    () => ({
      preset: selectedHeatmapDate ? 'custom' : range,
      startDate: selectedHeatmapDate ?? undefined,
      endDate: selectedHeatmapDate ?? undefined,
      granularity,
      model: modelFilter || undefined,
      provider: providerFilter || undefined,
      workspace: workspaceFilter || undefined,
      search: debouncedSearch || undefined,
      sortBy,
      sortOrder,
      page,
      pageSize,
    }),
    [
      range,
      selectedHeatmapDate,
      granularity,
      modelFilter,
      providerFilter,
      workspaceFilter,
      debouncedSearch,
      sortBy,
      sortOrder,
      page,
    ],
  );

  const [bundle, setBundle] = useState<DeepSeekHarnessBundleResponse | null>(() =>
    peekCachedDeepSeekHarnessUsage(query),
  );
  const [loading, setLoading] = useState(!bundle);
  const [syncing, setSyncing] = useState(false);
  const [rebuilding, setRebuilding] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [selectedSessionId, setSelectedSessionId] = useState<string | null>(null);
  const [sessionDetail, setSessionDetail] = useState<DeepSeekSessionDetailResponse | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);

  const querySeqRef = useRef(0);
  const initialSyncedRef = useRef(false);

  const loadQuery = useCallback(async (q: DeepSeekHarnessQueryRequest) => {
    const seq = ++querySeqRef.current;
    const hit = peekCachedDeepSeekHarnessUsage(q);
    if (hit) {
      setBundle(hit);
      setLoading(false);
    } else {
      setLoading((prev) => prev || !bundle);
    }
    try {
      const res = await queryDeepSeekHarnessUsage(q);
      if (seq !== querySeqRef.current) return;
      setBundle(res);
      setError(null);
    } catch (err) {
      if (seq !== querySeqRef.current) return;
      setError(
        t('deepseekHarnessUsage.errors.loadFailed', {
          error: String(err),
          defaultValue: isZh
            ? `读取 DeepSeek Harness 会话用量失败：${String(err)}`
            : `Failed to load DeepSeek Harness usage: ${String(err)}`,
        }),
      );
    } finally {
      if (seq === querySeqRef.current) {
        setLoading(false);
      }
    }
  }, [bundle, isZh, t]);

  const runSync = useCallback(
    async (rebuild: boolean) => {
      if (syncing) return;
      setSyncing(true);
      setRebuilding(rebuild);
      setError(null);
      try {
        const res = await syncDeepSeekHarnessUsage(rebuild, query);
        setBundle(res);
      } catch (err) {
        setError(
          t('deepseekHarnessUsage.errors.syncFailed', {
            error: String(err),
            defaultValue: isZh
              ? `扫描 DeepSeek Harness 日志失败：${String(err)}`
              : `Failed to scan DeepSeek Harness logs: ${String(err)}`,
          }),
        );
      } finally {
        setSyncing(false);
        setRebuilding(false);
        setLoading(false);
      }
    },
    [isZh, query, syncing, t],
  );

  useEffect(() => {
    void loadQuery(query);
  }, [loadQuery, query]);

  useEffect(() => {
    if (initialSyncedRef.current) return;
    initialSyncedRef.current = true;
    void runSync(false);
  }, [runSync]);

  const handleRebuild = useCallback(async () => {
    const ok = await confirmDialog(
      t(
        'deepseekHarnessUsage.rebuildConfirm.message',
        isZh
          ? '会重新扫描本机现存的 DeepSeek Harness 会话日志并刷新统计（已删除会话的历史用量记录将被保留）。确认继续？'
          : 'This will rescan all existing DeepSeek Harness session logs and refresh totals (historical records of deleted sessions will be preserved). Continue?',
      ),
      {
        title: t(
          'deepseekHarnessUsage.rebuildConfirm.title',
          isZh ? '重新扫描' : 'Rescan Sessions',
        ),
        kind: 'warning',
      },
    );
    if (!ok) return;
    await runSync(true);
  }, [isZh, runSync, t]);

  const handleChooseDataDir = useCallback(async () => {
    const picked = await openDialog({
      directory: true,
      multiple: false,
      defaultPath: bundle?.settings.effectiveDataDir,
      title: isZh ? '选择 DeepSeek Harness 数据目录（.dsh）' : 'Select DeepSeek Harness Data Directory (.dsh)',
    });
    if (typeof picked !== 'string' || !picked.trim()) return;
    setSyncing(true);
    setError(null);
    try {
      const res = await setDeepSeekHarnessDataDir(picked, query);
      setBundle(res);
    } catch (err) {
      setError(String(err));
    } finally {
      setSyncing(false);
    }
  }, [bundle?.settings.effectiveDataDir, isZh, query]);

  const handleResetDataDir = useCallback(async () => {
    setSyncing(true);
    setError(null);
    try {
      const res = await setDeepSeekHarnessDataDir(null, query);
      setBundle(res);
    } catch (err) {
      setError(String(err));
    } finally {
      setSyncing(false);
    }
  }, [query]);

  const openSessionDetail = useCallback(async (sessionId: string) => {
    setSelectedSessionId(sessionId);
    setSessionDetail(null);
    setDetailError(null);
    setDetailLoading(true);
    try {
      const detail = await getDeepSeekHarnessSessionDetail(sessionId);
      setSessionDetail(detail);
    } catch (err) {
      setDetailError(String(err));
    } finally {
      setDetailLoading(false);
    }
  }, []);

  const closeSessionDetail = useCallback(() => {
    setSelectedSessionId(null);
    setSessionDetail(null);
    setDetailError(null);
  }, []);

  useEffect(() => {
    if (!selectedSessionId) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        closeSessionDetail();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [closeSessionDetail, selectedSessionId]);

  const handleSort = (field: DeepSeekSessionSortField) => {
    setPage(1);
    if (sortBy === field) {
      setSortOrder((prev) => (prev === 'desc' ? 'asc' : 'desc'));
    } else {
      setSortBy(field);
      setSortOrder('desc');
    }
  };

  const renderSortIcon = (field: DeepSeekSessionSortField) => {
    if (sortBy !== field) return null;
    return sortOrder === 'desc' ? <ArrowDown size={12} /> : <ArrowUp size={12} />;
  };

  const rangeOptions = useMemo<SingleSelectOption[]>(
    () => [
      { value: 'today', label: isZh ? '今天' : 'Today' },
      { value: '7d', label: isZh ? '近 7 天' : 'Last 7 Days' },
      { value: '30d', label: isZh ? '近 30 天' : 'Last 30 Days' },
      { value: 'month', label: isZh ? '本月' : 'This Month' },
      { value: 'all', label: isZh ? '全部时间' : 'All Time' },
    ],
    [isZh],
  );

  const granularityOptions = useMemo<SingleSelectOption[]>(
    () => [
      { value: 'day', label: isZh ? '按天' : 'Daily' },
      { value: 'week', label: isZh ? '按周' : 'Weekly' },
      { value: 'month', label: isZh ? '按月' : 'Monthly' },
    ],
    [isZh],
  );

  const modelOptions = useMemo<SingleSelectOption[]>(() => {
    const base: SingleSelectOption[] = [
      { value: '', label: isZh ? '全部模型' : 'All Models' },
    ];
    for (const item of bundle?.summary.filterOptions.models ?? []) {
      base.push({ value: item.value, label: `${item.label} (${item.count})` });
    }
    return base;
  }, [bundle?.summary.filterOptions.models, isZh]);

  const providerOptions = useMemo<SingleSelectOption[]>(() => {
    const base: SingleSelectOption[] = [
      { value: '', label: isZh ? '全部渠道' : 'All Providers' },
    ];
    for (const item of bundle?.summary.filterOptions.providers ?? []) {
      base.push({ value: item.value, label: `${item.label} (${item.count})` });
    }
    return base;
  }, [bundle?.summary.filterOptions.providers, isZh]);

  const workspaceOptions = useMemo<SingleSelectOption[]>(() => {
    const base: SingleSelectOption[] = [
      { value: '', label: isZh ? '全部工作区' : 'All Workspaces' },
    ];
    for (const item of bundle?.summary.filterOptions.workspaces ?? []) {
      base.push({ value: item.value, label: `${item.label} (${item.count})` });
    }
    return base;
  }, [bundle?.summary.filterOptions.workspaces, isZh]);

  const summary = bundle?.summary;
  const kpi = summary?.kpi;
  const exact = kpi?.exact;
  const sessions = bundle?.sessions;
  const settings = bundle?.settings;
  const cacheTotal = (exact?.cacheReadTokens ?? 0) + (exact?.cacheWriteTokens ?? 0);
  const hasAnyData = (kpi?.totalSessions ?? 0) > 0 || (kpi?.totalSteps ?? 0) > 0;

  return (
    <main className="main-content accounts-page">
      <div className="page-tabs-row" style={{ marginBottom: 12 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <DeepSeekHarnessIcon style={{ width: 28, height: 28 }} />
          <div>
            <h2 style={{ margin: 0, fontSize: 18, fontWeight: 700 }}>
              {t('deepseekHarnessUsage.pageTitle', 'DeepSeek Harness')}
            </h2>
            <p style={{ margin: 0, fontSize: 12, color: 'var(--text-secondary)' }}>
              {isZh
                ? '只读扫描本机 DeepSeek Harness 会话日志（~/.dsh/sessions），后台定时归档并永久保留已删除会话的 Token 用量'
                : 'Read-only scanner for local DeepSeek Harness sessions (~/.dsh/sessions) with background archival preserving deleted session usage'}
            </p>
          </div>
        </div>
      </div>

      <div className="ag-token-usage-panel">
        {settings ? (
          <div className="ag-token-usage__dir-bar">
            <span className="ag-token-usage__dir-path">
              <FolderOpen size={14} />
              <span>{isZh ? '数据目录：' : 'Data Dir:'}</span>
              <code title={settings.effectiveDataDir}>{settings.effectiveDataDir}</code>
              {settings.isCustomDataDir ? (
                <span className="ag-token-usage__custom-pill">
                  {isZh ? '自定义' : 'Custom'}
                </span>
              ) : null}
            </span>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => void handleChooseDataDir()}
              disabled={syncing}
            >
              {isZh ? '更改目录' : 'Change Folder'}
            </button>
            {settings.isCustomDataDir ? (
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => void handleResetDataDir()}
                disabled={syncing}
              >
                {isZh ? '恢复默认' : 'Reset Default'}
              </button>
            ) : null}
          </div>
        ) : null}

        <div className="ag-token-usage__toolbar">
          <label className="ag-token-usage__field">
            <span>{isZh ? '时间范围' : 'Time Range'}</span>
            <SingleSelectDropdown
              value={range}
              options={rangeOptions}
              onChange={(val) => {
                setPage(1);
                setSelectedHeatmapDate(null);
                setRange(normalizeDeepSeekHarnessRange(val));
              }}
              ariaLabel={isZh ? '时间范围' : 'Time Range'}
              menuWidth={150}
              menuMaxHeight={240}
            />
          </label>

          <label className="ag-token-usage__field">
            <span>{isZh ? '趋势粒度' : 'Granularity'}</span>
            <SingleSelectDropdown
              value={granularity}
              options={granularityOptions}
              onChange={(val) => {
                setGranularity(val === 'week' || val === 'month' ? val : 'day');
              }}
              ariaLabel={isZh ? '趋势粒度' : 'Granularity'}
              menuWidth={140}
              menuMaxHeight={220}
            />
          </label>

          <label className="ag-token-usage__field">
            <span>{isZh ? '模型' : 'Model'}</span>
            <SingleSelectDropdown
              value={modelFilter}
              options={modelOptions}
              onChange={(val) => {
                setPage(1);
                setModelFilter(val);
              }}
              ariaLabel={isZh ? '模型' : 'Model'}
              menuWidth={260}
              menuMaxHeight={280}
            />
          </label>

          <label className="ag-token-usage__field">
            <span>{isZh ? '渠道 / Provider' : 'Provider'}</span>
            <SingleSelectDropdown
              value={providerFilter}
              options={providerOptions}
              onChange={(val) => {
                setPage(1);
                setProviderFilter(val);
              }}
              ariaLabel={isZh ? '渠道' : 'Provider'}
              menuWidth={210}
              menuMaxHeight={280}
            />
          </label>

          <label className="ag-token-usage__field">
            <span>{isZh ? '工作区' : 'Workspace'}</span>
            <SingleSelectDropdown
              value={workspaceFilter}
              options={workspaceOptions}
              onChange={(val) => {
                setPage(1);
                setWorkspaceFilter(val);
              }}
              ariaLabel={isZh ? '工作区' : 'Workspace'}
              menuWidth={240}
              menuMaxHeight={280}
            />
          </label>

          <div className="ag-token-usage__actions">
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => void runSync(false)}
              disabled={syncing}
            >
              <RefreshCw size={14} className={syncing && !rebuilding ? 'spin' : undefined} />
              {isZh ? '刷新' : 'Refresh'}
            </button>
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => void handleRebuild()}
              disabled={syncing}
            >
              <RotateCcw size={14} className={rebuilding ? 'spin' : undefined} />
              {isZh ? '重新扫描' : 'Rescan'}
            </button>
          </div>
        </div>

        <div className="ag-token-usage__status" role="status">
          <span className="ag-token-usage__status-item">
            {syncing
              ? isZh
                ? '正在扫描 DeepSeek Harness 会话日志…'
                : 'Scanning DeepSeek Harness session logs…'
              : summary
                ? isZh
                  ? `已扫描 ${summary.scan.totalSessionFiles} 个会话日志 · ${kpi?.totalSessions ?? 0} 个会话 · ${kpi?.totalSteps ?? 0} 次模型调用`
                  : `Scanned ${summary.scan.totalSessionFiles} files · ${kpi?.totalSessions ?? 0} sessions · ${kpi?.totalSteps ?? 0} LLM steps`
                : isZh
                  ? '尚未扫描'
                  : 'Not scanned yet'}
          </span>
          {summary ? (
            <>
              {summary.scan.deletedSessionsPreserved > 0 ? (
                <span className="ag-token-usage__status-item">
                  {isZh
                    ? `保留已删除会话 ${summary.scan.deletedSessionsPreserved} 个`
                    : `${summary.scan.deletedSessionsPreserved} deleted preserved`}
                </span>
              ) : null}
              <span className="ag-token-usage__status-item">
                {isZh
                  ? `缓存命中 ${summary.scan.cacheHits} / 新增 ${summary.scan.cacheMisses} (${summary.scan.scanDurationMs} ms)`
                  : `Cache ${summary.scan.cacheHits} hit / ${summary.scan.cacheMisses} new (${summary.scan.scanDurationMs} ms)`}
              </span>
              <span className="ag-token-usage__status-item">
                {isZh
                  ? `同步于 ${formatDateTimeShort(summary.scan.scannedAt, lang)}`
                  : `Synced ${formatDateTimeShort(summary.scan.scannedAt, lang)}`}
              </span>
            </>
          ) : null}
        </div>

        {error ? <div className="ag-token-usage__error">{error}</div> : null}

        <p className="ag-token-usage__hint">
          {isZh
            ? '只读解析 ~/.dsh/sessions/**/session.v4.jsonl.zstd 与 session_projcache，输出 Token 已严格拆分思考（Reasoning）与正文输出（零重复计数），后台每 60 秒自动增量归档防止删除会话导致记录丢失。'
            : 'Read-only scan of ~/.dsh/sessions/**/session.v4.jsonl.zstd & session_projcache. Reasoning and visible output tokens are strictly separated (zero double-counting), with automatic 60s background archival.'}
        </p>

        {loading && !bundle ? (
          <div className="ag-token-usage__empty">{isZh ? '加载中…' : 'Loading…'}</div>
        ) : !hasAnyData ? (
          <div className="ag-token-usage__empty">
            <h4>
              {isZh
                ? '当前筛选条件下暂无 DeepSeek Harness Token 用量记录'
                : 'No DeepSeek Harness token usage found for current filters'}
            </h4>
            <p>
              {summary?.scan.dataDirExists === false
                ? isZh
                  ? '未找到 DeepSeek Harness 数据目录（~/.dsh），请检查上方目录路径。'
                  : 'DeepSeek Harness data directory (~/.dsh) was not found. Please check the path above.'
                : isZh
                  ? '可尝试将时间范围切换为「全部时间」，或在使用 DeepSeek Harness 后点击刷新。'
                  : 'Try switching Time Range to "All Time" or click Refresh after using DeepSeek Harness.'}
            </p>
          </div>
        ) : (
          <>
            <section className="ag-token-usage__hero">
              <div className="ag-token-usage__hero-head">
                <div className="ag-token-usage__hero-total">
                  <div className="ag-token-usage__hero-icon" aria-hidden="true">
                    <Zap size={24} />
                  </div>
                  <div className="ag-token-usage__hero-total-meta">
                    <span>{isZh ? '合计精准 Tokens' : 'Total Exact Tokens'}</span>
                    <TokenAmount value={exact?.totalTokens ?? 0} lang={lang} compactDecimals={2} />
                    <span className="ag-token-usage__hero-sub">
                      {formatSessionUsageCount(exact?.totalTokens ?? 0)} tokens
                    </span>
                  </div>
                </div>

                <div className="ag-token-usage__hero-side">
                  <span>
                    <MessageSquare size={13} />
                    {isZh ? '会话数' : 'Sessions'}
                  </span>
                  <strong
                    title={
                      isZh
                        ? `活跃 ${kpi?.activeSessions ?? 0} · 归档 ${kpi?.archivedSessions ?? 0} · 已删除 ${kpi?.deletedSessions ?? 0}`
                        : `Active ${kpi?.activeSessions ?? 0} · Archived ${kpi?.archivedSessions ?? 0} · Deleted ${kpi?.deletedSessions ?? 0}`
                    }
                  >
                    {formatSessionUsageCount(kpi?.totalSessions ?? 0)}
                  </strong>

                  <span>
                    <Send size={13} />
                    {isZh ? '轮次 / 调用' : 'Turns / Steps'}
                  </span>
                  <strong>
                    {formatSessionUsageCount(kpi?.totalTurns ?? 0)} /{' '}
                    {formatSessionUsageCount(kpi?.totalSteps ?? 0)}
                  </strong>

                  <span>
                    <Wrench size={13} />
                    {isZh ? '工具调用' : 'Tool Calls'}
                  </span>
                  <strong>{formatSessionUsageCount(kpi?.totalToolCalls ?? 0)}</strong>

                  <span>
                    <Database size={13} />
                    {isZh ? '缓存命中率' : 'Cache Hit Rate'}
                  </span>
                  <strong>{`${(kpi?.cacheHitRatePercent ?? 0).toFixed(1)}%`}</strong>

                  <span>
                    <Activity size={13} />
                    {isZh ? '平均首字延迟' : 'Avg TTFT'}
                  </span>
                  <strong>{formatTtft(kpi?.avgTtftMs)}</strong>

                  <span>
                    <Gauge size={13} />
                    {isZh ? '平均输出速度' : 'Avg Speed'}
                  </span>
                  <strong>{formatTps(kpi?.avgDecodeTps)}</strong>
                </div>
              </div>

              <div className="ag-token-usage__cards">
                <article className="is-input">
                  <div className="ag-token-usage__card-head">
                    <ArrowDownToLine size={15} aria-hidden="true" />
                    <span>{isZh ? '未缓存输入 Tokens' : 'Uncached Input'}</span>
                  </div>
                  <TokenAmount value={exact?.inputTokens ?? 0} lang={lang} />
                  <span className="ag-token-usage__card-foot">
                    {sharePct(exact?.inputTokens ?? 0, exact?.totalTokens ?? 0)} ·{' '}
                    {formatSessionUsageCount(exact?.inputTokens ?? 0)}
                  </span>
                </article>

                <article className="is-thinking">
                  <div className="ag-token-usage__card-head">
                    <Brain size={15} aria-hidden="true" />
                    <span>{isZh ? '思考 Tokens' : 'Reasoning Tokens'}</span>
                  </div>
                  <TokenAmount value={exact?.thinkingTokens ?? 0} lang={lang} />
                  <span className="ag-token-usage__card-foot">
                    {sharePct(exact?.thinkingTokens ?? 0, exact?.totalTokens ?? 0)} ·{' '}
                    {formatSessionUsageCount(exact?.thinkingTokens ?? 0)}
                  </span>
                </article>

                <article className="is-output">
                  <div className="ag-token-usage__card-head">
                    <ArrowUpFromLine size={15} aria-hidden="true" />
                    <span>{isZh ? '正文输出 Tokens' : 'Visible Output'}</span>
                  </div>
                  <TokenAmount value={exact?.outputTokens ?? 0} lang={lang} />
                  <span className="ag-token-usage__card-foot">
                    {sharePct(exact?.outputTokens ?? 0, exact?.totalTokens ?? 0)} ·{' '}
                    {formatSessionUsageCount(exact?.outputTokens ?? 0)}
                  </span>
                </article>

                <article className="is-cache">
                  <div className="ag-token-usage__card-head">
                    <Database size={15} aria-hidden="true" />
                    <span>{isZh ? '缓存 Tokens' : 'Cache Tokens'}</span>
                  </div>
                  <TokenAmount value={cacheTotal} lang={lang} />
                  <span className="ag-token-usage__card-foot">
                    R: {formatSessionUsageTokensShort(exact?.cacheReadTokens ?? 0, lang, 1)} · W:{' '}
                    {formatSessionUsageTokensShort(exact?.cacheWriteTokens ?? 0, lang, 1)}
                  </span>
                </article>
              </div>
            </section>

            <AntigravityUsageTrend series={summary?.trend ?? []} />

            <AntigravityActivityHeatmap
              points={summary?.heatmap ?? []}
              selectedDate={selectedHeatmapDate}
              onSelectDate={(nextDate) => {
                setPage(1);
                setSelectedHeatmapDate(nextDate);
              }}
              lang={lang}
            />

            <div className="ag-token-usage__grids">
              <section className="ag-token-section">
                <div className="ag-token-section__head">
                  <h4>{isZh ? '按模型统计' : 'By Model'}</h4>
                </div>
                <div className="ag-token-table-wrap">
                  <table className="ag-token-table">
                    <thead>
                      <tr>
                        <th>{isZh ? '模型' : 'Model'}</th>
                        <th className="is-num">{isZh ? '调用' : 'Steps'}</th>
                        <th className="is-num">Input</th>
                        <th className="is-num">Reasoning</th>
                        <th className="is-num">Output</th>
                        <th className="is-num">Cache</th>
                        <th className="is-num">{isZh ? '合计' : 'Total'}</th>
                        <th className="is-num">{isZh ? '速度' : 'TPS'}</th>
                        <th className="is-num">%</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(summary?.byModel ?? []).map((row) => (
                        <tr
                          key={row.modelId}
                          className="is-clickable"
                          onClick={() => {
                            setPage(1);
                            setModelFilter(modelFilter === row.modelId ? '' : row.modelId);
                          }}
                        >
                          <td>
                            <div className="ag-token-cell-primary">
                              <span className="ag-token-cell-title" title={row.modelId}>
                                {row.modelId}
                              </span>
                              <span className="ag-token-cell-sub">
                                {row.providers.join(', ')} · {row.sessionCount}{' '}
                                {isZh ? '会话' : 'sessions'}
                              </span>
                            </div>
                          </td>
                          <td className="is-num">{formatSessionUsageCount(row.stepCount)}</td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.inputTokens} lang={lang} />
                          </td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.thinkingTokens} lang={lang} />
                          </td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.outputTokens} lang={lang} />
                          </td>
                          <td className="is-num">
                            <TokenAmount
                              value={row.exact.cacheReadTokens + row.exact.cacheWriteTokens}
                              lang={lang}
                            />
                          </td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.totalTokens} lang={lang} />
                          </td>
                          <td className="is-num">{formatTps(row.avgDecodeTps)}</td>
                          <td className="is-num">{row.sharePercent.toFixed(1)}%</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </section>

              <section className="ag-token-section">
                <div className="ag-token-section__head">
                  <h4>{isZh ? '按渠道 / Provider 统计' : 'By Provider'}</h4>
                </div>
                <div className="ag-token-table-wrap">
                  <table className="ag-token-table">
                    <thead>
                      <tr>
                        <th>{isZh ? '渠道' : 'Provider'}</th>
                        <th className="is-num">{isZh ? '调用' : 'Steps'}</th>
                        <th className="is-num">Input</th>
                        <th className="is-num">Cache</th>
                        <th className="is-num">{isZh ? '合计' : 'Total'}</th>
                        <th className="is-num">TTFT</th>
                        <th className="is-num">%</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(summary?.byProvider ?? []).map((row) => (
                        <tr
                          key={row.provider}
                          className="is-clickable"
                          onClick={() => {
                            setPage(1);
                            setProviderFilter(providerFilter === row.provider ? '' : row.provider);
                          }}
                        >
                          <td>
                            <div className="ag-token-cell-primary">
                              <span className="ag-token-cell-title">{row.provider}</span>
                              <span className="ag-token-cell-sub">
                                {row.models.length} {isZh ? '模型' : 'models'} · {row.sessionCount}{' '}
                                {isZh ? '会话' : 'sessions'}
                              </span>
                            </div>
                          </td>
                          <td className="is-num">{formatSessionUsageCount(row.stepCount)}</td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.inputTokens} lang={lang} />
                          </td>
                          <td className="is-num">
                            <TokenAmount
                              value={row.exact.cacheReadTokens + row.exact.cacheWriteTokens}
                              lang={lang}
                            />
                          </td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.totalTokens} lang={lang} />
                          </td>
                          <td className="is-num">{formatTtft(row.avgTtftMs)}</td>
                          <td className="is-num">{row.sharePercent.toFixed(1)}%</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </section>
            </div>

            {(summary?.byWorkspace ?? []).length > 0 ? (
              <section className="ag-token-section">
                <div className="ag-token-section__head">
                  <h4>{isZh ? '按工作区统计' : 'By Workspace'}</h4>
                </div>
                <div className="ag-token-table-wrap">
                  <table className="ag-token-table">
                    <thead>
                      <tr>
                        <th>{isZh ? '工作区' : 'Workspace'}</th>
                        <th className="is-num">{isZh ? '会话' : 'Sessions'}</th>
                        <th className="is-num">{isZh ? '调用' : 'Steps'}</th>
                        <th className="is-num">Input</th>
                        <th className="is-num">Reasoning</th>
                        <th className="is-num">Output</th>
                        <th className="is-num">Cache</th>
                        <th className="is-num">{isZh ? '合计' : 'Total'}</th>
                        <th className="is-num">%</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(summary?.byWorkspace ?? []).map((row) => (
                        <tr
                          key={row.workspaceKey}
                          className="is-clickable"
                          onClick={() => {
                            if (!row.workspacePath) return;
                            setPage(1);
                            setWorkspaceFilter(
                              workspaceFilter === row.workspacePath ? '' : row.workspacePath,
                            );
                          }}
                        >
                          <td>
                            <div className="ag-token-cell-primary">
                              <span className="ag-token-cell-title">{row.workspaceName}</span>
                              {row.workspacePath ? (
                                <span className="ag-token-cell-sub" title={row.workspacePath}>
                                  {row.workspacePath}
                                </span>
                              ) : null}
                            </div>
                          </td>
                          <td className="is-num">{formatSessionUsageCount(row.sessionCount)}</td>
                          <td className="is-num">{formatSessionUsageCount(row.stepCount)}</td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.inputTokens} lang={lang} />
                          </td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.thinkingTokens} lang={lang} />
                          </td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.outputTokens} lang={lang} />
                          </td>
                          <td className="is-num">
                            <TokenAmount
                              value={row.exact.cacheReadTokens + row.exact.cacheWriteTokens}
                              lang={lang}
                            />
                          </td>
                          <td className="is-num">
                            <TokenAmount value={row.exact.totalTokens} lang={lang} />
                          </td>
                          <td className="is-num">{row.sharePercent.toFixed(1)}%</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </section>
            ) : null}

            <section className="ag-token-section">
              <div className="ag-token-section__head">
                <h4>
                  {isZh ? '会话明细' : 'Sessions'} ({sessions?.total ?? 0})
                </h4>
                <div className="ag-token-search-wrap">
                  <Search size={14} />
                  <input
                    type="text"
                    value={searchInput}
                    onChange={(e) => setSearchInput(e.target.value)}
                    placeholder={
                      isZh
                        ? '搜索会话标题、ID、模型、渠道或工作区…'
                        : 'Search title, ID, model, provider, or workspace…'
                    }
                  />
                  {searchInput ? (
                    <button
                      type="button"
                      className="ag-token-search-clear"
                      onClick={() => setSearchInput('')}
                      aria-label={isZh ? '清除搜索' : 'Clear search'}
                    >
                      <X size={13} />
                    </button>
                  ) : null}
                </div>
              </div>

              <div className="ag-token-table-wrap">
                <table className="ag-token-table">
                  <thead>
                    <tr>
                      <th className="is-sortable" onClick={() => handleSort('title')}>
                        {isZh ? '会话' : 'Session'} {renderSortIcon('title')}
                      </th>
                      <th className="is-sortable" onClick={() => handleSort('model')}>
                        {isZh ? '主模型 / 渠道' : 'Model / Provider'} {renderSortIcon('model')}
                      </th>
                      <th className="is-num is-sortable" onClick={() => handleSort('stepCount')}>
                        {isZh ? '调用' : 'Steps'} {renderSortIcon('stepCount')}
                      </th>
                      <th className="is-num is-sortable" onClick={() => handleSort('inputTokens')}>
                        Input {renderSortIcon('inputTokens')}
                      </th>
                      <th className="is-num is-sortable" onClick={() => handleSort('thinkingTokens')}>
                        Reasoning {renderSortIcon('thinkingTokens')}
                      </th>
                      <th className="is-num is-sortable" onClick={() => handleSort('outputTokens')}>
                        Output {renderSortIcon('outputTokens')}
                      </th>
                      <th className="is-num is-sortable" onClick={() => handleSort('cacheReadTokens')}>
                        Cache {renderSortIcon('cacheReadTokens')}
                      </th>
                      <th className="is-num is-sortable" onClick={() => handleSort('totalTokens')}>
                        {isZh ? '合计' : 'Total'} {renderSortIcon('totalTokens')}
                      </th>
                      <th
                        className="is-num is-sortable"
                        onClick={() => handleSort('lastModifiedTime')}
                      >
                        {isZh ? '最近活跃' : 'Last Active'} {renderSortIcon('lastModifiedTime')}
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {(sessions?.items ?? []).map((item) => (
                      <tr
                        key={item.sessionId}
                        className="is-clickable"
                        onClick={() => void openSessionDetail(item.sessionId)}
                      >
                        <td>
                          <div className="ag-token-cell-primary">
                            <span className="ag-token-cell-title" title={item.title}>
                              {item.title}
                              {item.status === 'deleted' ? (
                                <>
                                  {' '}
                                  <span className="ag-source-badge">
                                    {isZh ? '已删除' : 'Deleted'}
                                  </span>
                                </>
                              ) : item.status === 'archived' ? (
                                <>
                                  {' '}
                                  <span className="ag-source-badge">
                                    {isZh ? '已归档' : 'Archived'}
                                  </span>
                                </>
                              ) : null}
                            </span>
                            <span className="ag-token-cell-sub" title={item.workspacePath}>
                              {item.workspaceName} · {item.turnCount} {isZh ? '轮' : 'turns'}
                            </span>
                          </div>
                        </td>
                        <td>
                          <div className="ag-token-cell-primary">
                            <span
                              className="ag-token-cell-title"
                              title={item.models.join(', ')}
                            >
                              {item.primaryModel}
                            </span>
                            <span
                              className="ag-token-cell-sub"
                              title={item.providers.join(', ')}
                            >
                              {item.providers.join(', ')}
                            </span>
                          </div>
                        </td>
                        <td className="is-num">{formatSessionUsageCount(item.stepCount)}</td>
                        <td className="is-num">
                          <TokenAmount value={item.exact.inputTokens} lang={lang} />
                        </td>
                        <td className="is-num">
                          <TokenAmount value={item.exact.thinkingTokens} lang={lang} />
                        </td>
                        <td className="is-num">
                          <TokenAmount value={item.exact.outputTokens} lang={lang} />
                        </td>
                        <td className="is-num">
                          <TokenAmount
                            value={item.exact.cacheReadTokens + item.exact.cacheWriteTokens}
                            lang={lang}
                          />
                        </td>
                        <td className="is-num">
                          <TokenAmount value={item.exact.totalTokens} lang={lang} />
                        </td>
                        <td className="is-num">
                          {formatDateTimeShort(item.lastModifiedTime, lang)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>

              {sessions && sessions.totalPages > 1 ? (
                <div className="ag-token-pagination">
                  <span>
                    {isZh
                      ? `第 ${sessions.page} / ${sessions.totalPages} 页（共 ${sessions.total} 条）`
                      : `Page ${sessions.page} / ${sessions.totalPages} (${sessions.total} total)`}
                  </span>
                  <div className="ag-token-pagination__btns">
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={sessions.page <= 1}
                      onClick={() => setPage((p) => Math.max(1, p - 1))}
                    >
                      <ChevronLeft size={14} />
                    </button>
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={sessions.page >= sessions.totalPages}
                      onClick={() => setPage((p) => p + 1)}
                    >
                      <ChevronRight size={14} />
                    </button>
                  </div>
                </div>
              ) : null}
            </section>
          </>
        )}
      </div>

      {selectedSessionId
        ? createPortal(
            <div
              className="modal-overlay ag-conv-modal-backdrop"
              onClick={(e) => {
                if (e.target === e.currentTarget) closeSessionDetail();
              }}
            >
              <div
                className="modal ag-conv-modal"
                role="dialog"
                aria-modal="true"
                aria-labelledby="dsh-session-modal-title"
              >
                <div className="ag-conv-modal__header">
                  <div className="ag-conv-modal__title-wrap">
                    <h3 id="dsh-session-modal-title" className="ag-conv-modal__title">
                      {sessionDetail?.summary.title || selectedSessionId}
                    </h3>
                    {sessionDetail ? (
                      <div className="ag-conv-modal__meta">
                        <span className="ag-source-badge">
                          {sessionDetail.summary.status === 'deleted'
                            ? isZh
                              ? '已删除'
                              : 'Deleted'
                            : sessionDetail.summary.status === 'archived'
                              ? isZh
                                ? '已归档'
                                : 'Archived'
                              : isZh
                                ? '活跃'
                                : 'Active'}
                        </span>
                        <span>{sessionDetail.summary.sessionId}</span>
                        {sessionDetail.summary.workspacePath ? (
                          <span>{sessionDetail.summary.workspacePath}</span>
                        ) : null}
                        <span>
                          {formatDateTimeShort(sessionDetail.summary.lastModifiedTime, lang)}
                        </span>
                      </div>
                    ) : null}
                  </div>
                  <button
                    type="button"
                    className="ag-token-summary__icon-btn"
                    onClick={closeSessionDetail}
                    aria-label={isZh ? '关闭' : 'Close'}
                  >
                    <X size={16} />
                  </button>
                </div>

                <div className="modal-body ag-conv-modal__body">
                  {detailLoading ? (
                    <div className="ag-token-usage__empty">
                      {isZh ? '加载中…' : 'Loading…'}
                    </div>
                  ) : detailError ? (
                    <div className="ag-token-usage__error">{detailError}</div>
                  ) : sessionDetail ? (
                    <>
                      <div className="ag-conv-modal__kpis">
                        <div className="ag-conv-modal__kpi">
                          <span>{isZh ? '合计 Tokens' : 'Total Tokens'}</span>
                          <TokenAmount
                            value={sessionDetail.summary.exact.totalTokens}
                            lang={lang}
                            compactDecimals={2}
                          />
                        </div>
                        <div className="ag-conv-modal__kpi">
                          <span>Input</span>
                          <TokenAmount
                            value={sessionDetail.summary.exact.inputTokens}
                            lang={lang}
                          />
                        </div>
                        <div className="ag-conv-modal__kpi">
                          <span>Reasoning</span>
                          <TokenAmount
                            value={sessionDetail.summary.exact.thinkingTokens}
                            lang={lang}
                          />
                        </div>
                        <div className="ag-conv-modal__kpi">
                          <span>Output</span>
                          <TokenAmount
                            value={sessionDetail.summary.exact.outputTokens}
                            lang={lang}
                          />
                        </div>
                        <div className="ag-conv-modal__kpi">
                          <span>Cache</span>
                          <TokenAmount
                            value={
                              sessionDetail.summary.exact.cacheReadTokens +
                              sessionDetail.summary.exact.cacheWriteTokens
                            }
                            lang={lang}
                          />
                        </div>
                        <div className="ag-conv-modal__kpi">
                          <span>TTFT / TPS</span>
                          <strong>
                            {formatTtft(sessionDetail.summary.avgTtftMs)} /{' '}
                            {formatTps(sessionDetail.summary.avgDecodeTps)}
                          </strong>
                        </div>
                      </div>

                      <section className="ag-token-section">
                        <h4>
                          {isZh ? '每次模型调用明细' : 'Model Step Breakdown'} (
                          {sessionDetail.steps.length})
                        </h4>
                        <div className="ag-token-table-wrap">
                          <table className="ag-token-table">
                            <thead>
                              <tr>
                                <th>#</th>
                                <th>{isZh ? '时间' : 'Time'}</th>
                                <th>{isZh ? '模型 / 渠道' : 'Model / Provider'}</th>
                                <th className="is-num">Input</th>
                                <th className="is-num">Reasoning</th>
                                <th className="is-num">Output</th>
                                <th className="is-num">Cache</th>
                                <th className="is-num">{isZh ? '合计' : 'Total'}</th>
                                <th className="is-num">TTFT</th>
                                <th className="is-num">TPS</th>
                              </tr>
                            </thead>
                            <tbody>
                              {sessionDetail.steps.map((st, idx) => (
                                <tr key={`${st.seq}-${idx}`}>
                                  <td>
                                    T{st.turn}·S{st.step}
                                  </td>
                                  <td>{formatDateTimeShort(st.timestamp, lang)}</td>
                                  <td>
                                    <div className="ag-token-cell-primary">
                                      <span className="ag-token-cell-title">{st.model}</span>
                                      <span className="ag-token-cell-sub">{st.provider}</span>
                                    </div>
                                  </td>
                                  <td className="is-num">
                                    <TokenAmount value={st.exact.inputTokens} lang={lang} />
                                  </td>
                                  <td className="is-num">
                                    <TokenAmount value={st.exact.thinkingTokens} lang={lang} />
                                  </td>
                                  <td className="is-num">
                                    <TokenAmount value={st.exact.outputTokens} lang={lang} />
                                  </td>
                                  <td className="is-num">
                                    <TokenAmount
                                      value={st.exact.cacheReadTokens + st.exact.cacheWriteTokens}
                                      lang={lang}
                                    />
                                  </td>
                                  <td className="is-num">
                                    <TokenAmount value={st.exact.totalTokens} lang={lang} />
                                  </td>
                                  <td className="is-num">{formatTtft(st.ttftMs)}</td>
                                  <td className="is-num">{formatTps(st.decodeTps)}</td>
                                </tr>
                              ))}
                            </tbody>
                          </table>
                        </div>
                      </section>
                    </>
                  ) : null}
                </div>
              </div>
            </div>,
            document.body,
          )
        : null}
    </main>
  );
}
