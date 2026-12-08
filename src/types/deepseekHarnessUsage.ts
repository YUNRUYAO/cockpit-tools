import type {
  AntigravityUsageRangePreset,
  ExactTokenTotals,
  HeatmapDayPoint,
  SortDirection,
  TimeBucketPoint,
  TimeGranularity,
} from './antigravityTokenUsage';

export type DeepSeekHarnessRangePreset = AntigravityUsageRangePreset;

export type DeepSeekSessionSortField =
  | 'lastModifiedTime'
  | 'totalTokens'
  | 'inputTokens'
  | 'outputTokens'
  | 'thinkingTokens'
  | 'cacheReadTokens'
  | 'stepCount'
  | 'turnCount'
  | 'title'
  | 'model'
  | 'provider'
  | 'workspace';

export interface DeepSeekHarnessUsageSettings {
  customDataDir: string | null;
  effectiveDataDir: string;
  defaultDataDir: string;
  isCustomDataDir: boolean;
}

export interface DeepSeekHarnessQueryRequest {
  preset?: DeepSeekHarnessRangePreset | 'custom';
  startDate?: string | null;
  endDate?: string | null;
  granularity?: TimeGranularity;
  model?: string | null;
  provider?: string | null;
  workspace?: string | null;
  search?: string | null;
  sortBy?: DeepSeekSessionSortField;
  sortOrder?: SortDirection;
  page?: number;
  pageSize?: number;
}

export interface DeepSeekHarnessKpi {
  totalSessions: number;
  activeSessions: number;
  archivedSessions: number;
  deletedSessions: number;
  totalTurns: number;
  totalSteps: number;
  totalToolCalls: number;
  exact: ExactTokenTotals;
  cacheHitRatePercent: number;
  avgTtftMs: number | null;
  avgDecodeTps: number | null;
}

export interface DeepSeekModelUsageSummary {
  modelId: string;
  providers: string[];
  sessionCount: number;
  stepCount: number;
  exact: ExactTokenTotals;
  sharePercent: number;
  avgTtftMs: number | null;
  avgDecodeTps: number | null;
}

export interface DeepSeekProviderUsageSummary {
  provider: string;
  models: string[];
  sessionCount: number;
  stepCount: number;
  exact: ExactTokenTotals;
  sharePercent: number;
  avgTtftMs: number | null;
  avgDecodeTps: number | null;
}

export interface DeepSeekWorkspaceUsageSummary {
  workspaceKey: string;
  workspacePath: string;
  workspaceName: string;
  sessionCount: number;
  stepCount: number;
  exact: ExactTokenTotals;
  sharePercent: number;
  lastActiveTime: string | null;
}

export interface DeepSeekCatalogOption {
  value: string;
  label: string;
  sublabel?: string | null;
  count: number;
}

export interface DeepSeekFilterOptions {
  models: DeepSeekCatalogOption[];
  providers: DeepSeekCatalogOption[];
  workspaces: DeepSeekCatalogOption[];
}

export interface DeepSeekScanMetadata {
  dataDir: string;
  dataDirExists: boolean;
  scannedAt: string;
  scanDurationMs: number;
  totalSessionFiles: number;
  cacheHits: number;
  cacheMisses: number;
  deletedSessionsPreserved: number;
  warnings: string[];
}

export interface DeepSeekUsageSummaryResponse {
  kpi: DeepSeekHarnessKpi;
  byModel: DeepSeekModelUsageSummary[];
  byProvider: DeepSeekProviderUsageSummary[];
  byWorkspace: DeepSeekWorkspaceUsageSummary[];
  trend: TimeBucketPoint[];
  heatmap: HeatmapDayPoint[];
  filterOptions: DeepSeekFilterOptions;
  scan: DeepSeekScanMetadata;
}

export interface DeepSeekSessionSummaryItem {
  sessionId: string;
  title: string;
  preview: string;
  status: 'active' | 'archived' | 'deleted' | string;
  agentPreset: string;
  delegationDepth: number;
  workspacePath: string;
  workspaceName: string;
  createdAt: string | null;
  lastModifiedTime: string;
  turnCount: number;
  stepCount: number;
  toolCallCount: number;
  primaryModel: string;
  primaryProvider: string;
  models: string[];
  providers: string[];
  exact: ExactTokenTotals;
  avgTtftMs: number | null;
  avgDecodeTps: number | null;
}

export interface DeepSeekSessionListResponse {
  items: DeepSeekSessionSummaryItem[];
  total: number;
  page: number;
  pageSize: number;
  totalPages: number;
}

export interface DeepSeekStepRecord {
  seq: number;
  turn: number;
  step: number;
  timestamp: string | null;
  provider: string;
  model: string;
  messageId: string;
  exact: ExactTokenTotals;
  ttftMs: number | null;
  decodeMs: number | null;
  decodeTps: number | null;
}

export interface DeepSeekSessionDetailResponse {
  summary: DeepSeekSessionSummaryItem;
  byModel: DeepSeekModelUsageSummary[];
  byProvider: DeepSeekProviderUsageSummary[];
  steps: DeepSeekStepRecord[];
}

export interface DeepSeekHarnessBundleResponse {
  summary: DeepSeekUsageSummaryResponse;
  sessions: DeepSeekSessionListResponse;
  settings: DeepSeekHarnessUsageSettings;
}
