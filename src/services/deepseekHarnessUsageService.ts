import { invoke } from '@tauri-apps/api/core';
import type {
  DeepSeekHarnessBundleResponse,
  DeepSeekHarnessQueryRequest,
  DeepSeekHarnessRangePreset,
  DeepSeekHarnessUsageSettings,
  DeepSeekSessionDetailResponse,
} from '../types/deepseekHarnessUsage';

const RANGE_STORAGE_KEY = 'agtools.deepseek_harness.token_usage.range.v1';

const queryBundleCache = new Map<string, DeepSeekHarnessBundleResponse>();

export function normalizeDeepSeekHarnessRange(value: unknown): DeepSeekHarnessRangePreset {
  if (
    value === 'today' ||
    value === '7d' ||
    value === '30d' ||
    value === 'month' ||
    value === 'all'
  ) {
    return value;
  }
  return '30d';
}

export function getSavedDeepSeekHarnessRange(): DeepSeekHarnessRangePreset {
  if (typeof window === 'undefined') {
    return '30d';
  }
  try {
    return normalizeDeepSeekHarnessRange(window.localStorage.getItem(RANGE_STORAGE_KEY));
  } catch {
    return '30d';
  }
}

export function setSavedDeepSeekHarnessRange(next: DeepSeekHarnessRangePreset): void {
  if (typeof window === 'undefined') {
    return;
  }
  try {
    window.localStorage.setItem(RANGE_STORAGE_KEY, normalizeDeepSeekHarnessRange(next));
  } catch {
    // Ignore storage errors
  }
}

function cacheKey(query: DeepSeekHarnessQueryRequest = {}): string {
  return JSON.stringify({
    preset: query.preset ?? '30d',
    startDate: query.startDate ?? null,
    endDate: query.endDate ?? null,
    granularity: query.granularity ?? 'day',
    model: query.model ?? null,
    provider: query.provider ?? null,
    workspace: query.workspace ?? null,
    search: query.search ?? null,
    sortBy: query.sortBy ?? 'lastModifiedTime',
    sortOrder: query.sortOrder ?? 'desc',
    page: query.page ?? 1,
    pageSize: query.pageSize ?? 50,
  });
}

export function peekCachedDeepSeekHarnessUsage(
  query: DeepSeekHarnessQueryRequest = {},
): DeepSeekHarnessBundleResponse | null {
  return queryBundleCache.get(cacheKey(query)) ?? null;
}

export async function queryDeepSeekHarnessUsage(
  query: DeepSeekHarnessQueryRequest = {},
): Promise<DeepSeekHarnessBundleResponse> {
  const res = await invoke<DeepSeekHarnessBundleResponse>('deepseek_harness_query_usage', {
    query,
  });
  queryBundleCache.set(cacheKey(query), res);
  return res;
}

export async function syncDeepSeekHarnessUsage(
  rebuild = false,
  query: DeepSeekHarnessQueryRequest = {},
): Promise<DeepSeekHarnessBundleResponse> {
  const res = await invoke<DeepSeekHarnessBundleResponse>('deepseek_harness_sync_usage', {
    rebuild,
    query,
  });
  queryBundleCache.clear();
  queryBundleCache.set(cacheKey(query), res);
  return res;
}

export async function getDeepSeekHarnessSessionDetail(
  sessionId: string,
): Promise<DeepSeekSessionDetailResponse> {
  return await invoke<DeepSeekSessionDetailResponse>('deepseek_harness_get_session_detail', {
    sessionId,
  });
}

export async function getDeepSeekHarnessUsageSettings(): Promise<DeepSeekHarnessUsageSettings> {
  return await invoke<DeepSeekHarnessUsageSettings>('deepseek_harness_get_usage_settings');
}

export async function setDeepSeekHarnessDataDir(
  customDir: string | null,
  query: DeepSeekHarnessQueryRequest = {},
): Promise<DeepSeekHarnessBundleResponse> {
  const res = await invoke<DeepSeekHarnessBundleResponse>('deepseek_harness_set_usage_data_dir', {
    customDir,
    query,
  });
  queryBundleCache.clear();
  queryBundleCache.set(cacheKey(query), res);
  return res;
}
