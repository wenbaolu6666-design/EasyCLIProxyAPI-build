import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { translate, type AppLocale } from '../i18n';
import { normalizeAuthIndex } from './managementApi';
import {
  quotaKey,
  quotaProviderForFile,
  type AuthFile,
  type QuotaDisplayProvider,
  type QuotaRow,
  type QuotaState,
} from './quotaService';
import { getUsageOverview, getUsagePricing, type UsageOverview, type UsagePricing } from './usage';

export type QuotaWindowKind = 'five_hour' | 'daily' | 'weekly' | 'monthly' | 'other';
export type QuotaWindowMode = 'fixed' | 'rolling' | 'total' | 'non_window';
export type QuotaWindowSemanticGroup = 'standard' | 'model' | 'other';
export type QuotaWindowChannelRole = 'research' | 'campaign' | 'subscription';
export type QuotaWindowPreviousPeriod = 'previous' | 'previous_equal_range' | 'recent_day';

export type QuotaWindowModelScope =
  | { kind: 'all' }
  | { kind: 'family'; family: string; label: string }
  | {
      kind: 'channel';
      role: QuotaWindowChannelRole;
      untaggedDefaultRole: 'campaign' | 'subscription';
    };

export type QuotaWindowDefinition = {
  rowIndex: number;
  label: string;
  windowTitle: string;
  groupLabel?: string;
  groupDescription?: string;
  detail?: string;
  kind: QuotaWindowKind;
  semanticGroup: QuotaWindowSemanticGroup;
  windowMode: QuotaWindowMode;
  durationSeconds: number | null;
  cycleStartMs: number | null;
  cycleEndMs: number | null;
  resetAtMs?: number;
  resetText?: string;
  remainingPercent: number | null;
  usedPercent: number | null;
  quotaAvailable?: boolean;
  modelScope: QuotaWindowModelScope;
};

export type WindowUsageMetrics = {
  fromMs: number;
  toMs: number;
  matched: boolean;
  totalRequests: number;
  successCount: number;
  failureCount: number;
  totalTokens: number;
  estimatedCost: number;
  pricedRequests: number;
  successRate: number | null;
};

export type WindowUsageForecast = {
  requests: number;
  tokens: number;
  cost: number;
  basis: 'quota' | 'previous';
};

export type QuotaWindowUsageEntry = {
  definition: QuotaWindowDefinition;
  current: WindowUsageMetrics | null;
  previous: WindowUsageMetrics | null;
  previousPeriod: QuotaWindowPreviousPeriod | null;
  forecast: WindowUsageForecast | null;
};

export type CredentialHistoryUsageSummary = {
  authIndex: string;
  totalRequests: number;
  successCount: number;
  failureCount: number;
  totalTokens: number;
  estimatedCost: number;
  pricedRequests: number;
  successRate: number | null;
  firstSeenMs: number | null;
  lastSeenMs: number | null;
};

export const FIVE_HOUR_SECONDS = 18_000;
export const DAY_SECONDS = 86_400;
export const WEEK_SECONDS = 604_800;
export const MONTH_SECONDS = 30 * 86_400;

const ALL_LOCALES: readonly AppLocale[] = ['zh-CN', 'en', 'ja', 'ru', 'zh-TW', 'pt-BR'];
const QUERY_BUCKET_MS = 30_000;
const CACHE_TTL_MS = 30_000;
const MAX_CONCURRENT_QUERIES = 4;

const collectLocalizedPhrases = (
  keys: ReadonlyArray<Parameters<typeof translate>[1]>,
): string[] => {
  const set = new Set<string>();
  for (const locale of ALL_LOCALES) {
    for (const key of keys) {
      const value = translate(locale, key).trim().toLowerCase();
      if (value) set.add(value);
    }
  }
  return [...set];
};

const FIVE_HOUR_PHRASES = collectLocalizedPhrases([
  'quota.service.limit.fiveHours',
  'quota.service.window.fiveHour',
]);

const DAILY_PHRASES = collectLocalizedPhrases([
  'quota.service.daily',
]);

const WEEKLY_PHRASES = collectLocalizedPhrases([
  'quota.service.limit.week',
  'quota.service.weekly',
  'quota.service.window.sevenDay',
  'quota.service.window.sevenDayOAuth',
  'quota.service.window.sevenDayOpus',
  'quota.service.window.sevenDaySonnet',
  'quota.service.window.sevenDayCowork',
  'quota.service.window.sevenDayFable',
]);

const MONTHLY_PHRASES = collectLocalizedPhrases([
  'quota.service.limit.month',
  'quota.service.monthlyIncluded',
  'quota.service.kimi.monthlyTotal',
  'quota.service.kimi.monthlyCode',
  'quota.service.extraUsage',
]);

const NON_WINDOW_PHRASES = collectLocalizedPhrases([
  'quota.service.cloud.label',
  'quota.service.prepaidBalance',
  'quota.service.onDemand',
  'quota.service.xaiPaidAccount',
  'quota.service.individualSpendingLimit',
]);

const includesAny = (haystack: string, needles: readonly string[]): boolean =>
  needles.some((needle) => needle.length > 0 && haystack.includes(needle));

function inferDurationAndKind(text: string): { kind: QuotaWindowKind; durationSeconds: number | null } {
  const normalized = text.trim().toLowerCase();
  if (!normalized) return { kind: 'other', durationSeconds: null };
  if (includesAny(normalized, NON_WINDOW_PHRASES)) {
    return { kind: 'other', durationSeconds: null };
  }
  if (
    includesAny(normalized, FIVE_HOUR_PHRASES)
    || /(?:^|[^0-9])5\s*h(?:\b|[^a-z])/i.test(normalized)
    || /(?:^|[^0-9])5\s*(?:-\s*)?(?:hours?|小时|小時|時間|ч|horas?)/i.test(normalized)
  ) {
    return { kind: 'five_hour', durationSeconds: FIVE_HOUR_SECONDS };
  }
  if (
    includesAny(normalized, DAILY_PHRASES)
    || /(?:^|[^0-9])24\s*h(?:\b|[^a-z])/i.test(normalized)
    || /\bdaily\b|每日|日限|1\s*(?:-\s*)?(?:day|天|日|дн|dia)/i.test(normalized)
  ) {
    return { kind: 'daily', durationSeconds: DAY_SECONDS };
  }
  if (
    includesAny(normalized, WEEKLY_PHRASES)
    || /(?:^|[^0-9])7\s*d(?:\b|[^a-z])/i.test(normalized)
    || /(?:^|[^0-9])7\s*(?:-\s*)?(?:days?|天|日|日間|дн|dias?)/i.test(normalized)
    || /week|每?周|每?週|周限|週限|週間|недел|seman/i.test(normalized)
  ) {
    return { kind: 'weekly', durationSeconds: WEEK_SECONDS };
  }
  if (
    includesAny(normalized, MONTHLY_PHRASES)
    || /(?:^|[^0-9])30\s*d(?:\b|[^a-z])/i.test(normalized)
    || /month|每?月|月限|月度|月間|месяц|mensal/i.test(normalized)
  ) {
    return { kind: 'monthly', durationSeconds: MONTH_SECONDS };
  }

  const customHours = normalized.match(/(?:^|[^0-9])(\d{1,3})\s*(?:hours?|hr|h|小时|小時|時間|ч)(?:\b|[^a-z])/i);
  if (customHours) {
    const hours = Number(customHours[1]);
    if (hours > 0 && hours <= 744) {
      return {
        kind: hours === 5 ? 'five_hour' : hours === 24 ? 'daily' : 'other',
        durationSeconds: hours * 3_600,
      };
    }
  }

  const customDays = normalized.match(/(?:^|[^0-9])(\d{1,3})\s*(?:days?|天|日|日間)(?:\b|[^a-z])/i);
  if (customDays) {
    const days = Number(customDays[1]);
    if (days > 0 && days <= 366) {
      return {
        kind: days === 1 ? 'daily' : days === 7 ? 'weekly' : days >= 28 && days <= 31 ? 'monthly' : 'other',
        durationSeconds: days * DAY_SECONDS,
      };
    }
  }

  return { kind: 'other', durationSeconds: null };
}

const isResearchModelName = (modelName: string): boolean =>
  /(?:^|[-_/:])research(?:\b|[-_])/i.test(modelName.trim());

function detectRowChannelRole(row: QuotaRow): QuotaWindowChannelRole | null {
  if (row.kind === 'cloud-credits') return null;
  const hasProgress = (row.remainingPercent !== null && Number.isFinite(row.remainingPercent))
    || Boolean(row.quotaAvailable);
  if (!hasProgress) return null;
  const text = `${row.groupLabel ?? ''} ${row.windowLabel ?? ''} ${row.label}`.trim();
  if (!text) return null;
  if (/\bresearch\b|科研|thesis/i.test(text)) return 'research';
  if (/\bcampaign\b|\bgift\b|\bbonus\b|\bpromo(?:tion)?\b|活动|活動|赠送|贈送/i.test(text)) return 'campaign';
  if (/\bsubscription\b|\bmonthly\b|\bplan\b|订阅|訂閱|套餐/i.test(text)) return 'subscription';
  return null;
}

function inferChannelScope(
  row: QuotaRow,
  allRows?: readonly QuotaRow[],
): QuotaWindowModelScope | null {
  const role = detectRowChannelRole(row);
  if (!role) return null;

  const peerRows = allRows && allRows.length > 0 ? allRows : [row];
  let hasResearch = false;
  let hasCampaign = false;
  let hasSubscription = false;
  let campaignConsumed = false;

  for (const peer of peerRows) {
    const peerRole = detectRowChannelRole(peer);
    if (peerRole === 'research') hasResearch = true;
    if (peerRole === 'campaign') {
      hasCampaign = true;
      if (typeof peer.remainingPercent === 'number' && Number.isFinite(peer.remainingPercent) && peer.remainingPercent < 100) {
        campaignConsumed = true;
      }
    }
    if (peerRole === 'subscription') hasSubscription = true;
  }

  const needsChannelIsolation = role === 'research'
    || hasResearch
    || (hasCampaign && hasSubscription);
  if (!needsChannelIsolation) return null;

  const untaggedDefaultRole: 'campaign' | 'subscription' = hasCampaign && (campaignConsumed || !hasSubscription)
    ? 'campaign'
    : 'subscription';

  return {
    kind: 'channel',
    role,
    untaggedDefaultRole,
  };
}

function inferModelScope(
  row: QuotaRow,
  provider: QuotaDisplayProvider | null,
  allRows?: readonly QuotaRow[],
): QuotaWindowModelScope {
  const groupText = (row.groupLabel ?? '').trim();
  const fullText = `${groupText} ${row.label}`.toLowerCase();

  if (groupText) {
    if (/gemini/i.test(groupText)) return { kind: 'family', family: 'gemini', label: groupText };
    if (/claude/i.test(groupText)) return { kind: 'family', family: 'claude', label: groupText };
    if (/gpt|openai|codex/i.test(groupText)) return { kind: 'family', family: 'gpt', label: groupText };
    return { kind: 'family', family: groupText.toLowerCase(), label: groupText };
  }

  if (provider === 'claude') {
    if (/opus/i.test(fullText)) return { kind: 'family', family: 'opus', label: 'Opus' };
    if (/sonnet/i.test(fullText)) return { kind: 'family', family: 'sonnet', label: 'Sonnet' };
    if (/haiku/i.test(fullText)) return { kind: 'family', family: 'haiku', label: 'Haiku' };
    if (/fable/i.test(fullText)) return { kind: 'family', family: 'fable', label: 'Fable' };
  }

  const channelScope = inferChannelScope(row, allRows);
  if (channelScope) return channelScope;

  return { kind: 'all' };
}

export function matchesChannelScope(
  modelName: string,
  responseServiceTier: string,
  scope: Extract<QuotaWindowModelScope, { kind: 'channel' }>,
): boolean {
  const normalizedTier = responseServiceTier.trim().toLowerCase();
  const isResearch = normalizedTier === 'research' || isResearchModelName(modelName);
  if (scope.role === 'research') return isResearch;
  if (isResearch) return false;
  if (normalizedTier === 'campaign') return scope.role === 'campaign';
  if (normalizedTier === 'subscription') return scope.role === 'subscription';
  return scope.role === scope.untaggedDefaultRole;
}

export function matchesModelScope(
  modelName: string,
  scope: QuotaWindowModelScope,
  responseServiceTier = '',
): boolean {
  if (scope.kind === 'all') return true;
  if (scope.kind === 'channel') {
    return matchesChannelScope(modelName, responseServiceTier, scope);
  }
  const normalized = modelName.trim().toLowerCase();
  if (!normalized) return false;
  switch (scope.family) {
    case 'gemini':
      return normalized.includes('gemini');
    case 'claude':
      return normalized.includes('claude') || normalized.includes('sonnet') || normalized.includes('opus') || normalized.includes('haiku');
    case 'gpt':
      return normalized.includes('gpt') || normalized.includes('codex') || normalized.includes('o1') || normalized.includes('o3') || normalized.includes('o4');
    case 'opus':
      return normalized.includes('opus');
    case 'sonnet':
      return normalized.includes('sonnet');
    case 'haiku':
      return normalized.includes('haiku');
    case 'fable':
      return normalized.includes('fable') || normalized.includes('opus');
    default:
      return normalized.includes(scope.family);
  }
}

export function inferQuotaWindowDefinition(
  row: QuotaRow,
  rowIndex: number,
  provider: QuotaDisplayProvider | null,
  nowMs = Date.now(),
  allRows?: readonly QuotaRow[],
): QuotaWindowDefinition {
  const remainingPercent = row.remainingPercent !== null && Number.isFinite(row.remainingPercent)
    ? Math.max(0, Math.min(100, row.remainingPercent))
    : null;
  const usedPercent = remainingPercent === null
    ? null
    : Math.max(0, Math.min(100, 100 - remainingPercent));

  if (row.kind === 'cloud-credits') {
    return {
      rowIndex,
      label: row.label,
      windowTitle: row.windowLabel || row.label,
      groupLabel: row.groupLabel,
      groupDescription: row.groupDescription,
      detail: row.detail,
      kind: 'other',
      semanticGroup: 'other',
      windowMode: 'non_window',
      durationSeconds: null,
      cycleStartMs: null,
      cycleEndMs: null,
      resetAtMs: row.resetAtMs,
      resetText: row.reset,
      remainingPercent,
      usedPercent,
      quotaAvailable: row.quotaAvailable,
      modelScope: { kind: 'all' },
    };
  }

  const candidateText = row.windowLabel ? `${row.windowLabel} ${row.label}` : row.label;
  const normalizedCandidate = candidateText.trim().toLowerCase();
  const isExplicitNonWindow = includesAny(normalizedCandidate, NON_WINDOW_PHRASES);
  const { kind, durationSeconds } = inferDurationAndKind(candidateText);
  const modelScope = inferModelScope(row, provider, allRows);

  if (durationSeconds === null || durationSeconds <= 0) {
    const isTotalQuotaPool = !isExplicitNonWindow && (remainingPercent !== null || Boolean(row.quotaAvailable));
    if (isTotalQuotaPool) {
      const semanticGroup: QuotaWindowSemanticGroup = modelScope.kind === 'family' ? 'model' : 'standard';
      return {
        rowIndex,
        label: row.label,
        windowTitle: row.windowLabel || row.label,
        groupLabel: row.groupLabel,
        groupDescription: row.groupDescription,
        detail: row.detail,
        kind: 'other',
        semanticGroup,
        windowMode: 'total',
        durationSeconds: null,
        cycleStartMs: null,
        cycleEndMs: typeof row.resetAtMs === 'number' && Number.isFinite(row.resetAtMs) ? row.resetAtMs : nowMs,
        resetAtMs: row.resetAtMs,
        resetText: row.reset,
        remainingPercent,
        usedPercent,
        quotaAvailable: row.quotaAvailable,
        modelScope,
      };
    }

    return {
      rowIndex,
      label: row.label,
      windowTitle: row.windowLabel || row.label,
      groupLabel: row.groupLabel,
      groupDescription: row.groupDescription,
      detail: row.detail,
      kind: 'other',
      semanticGroup: 'other',
      windowMode: 'non_window',
      durationSeconds: null,
      cycleStartMs: null,
      cycleEndMs: null,
      resetAtMs: row.resetAtMs,
      resetText: row.reset,
      remainingPercent,
      usedPercent,
      quotaAvailable: row.quotaAvailable,
      modelScope,
    };
  }

  const durationMs = durationSeconds * 1000;
  const resetAtMs = typeof row.resetAtMs === 'number' && Number.isFinite(row.resetAtMs)
    ? row.resetAtMs
    : undefined;
  const hasAnchoredReset = resetAtMs !== undefined
    && resetAtMs > nowMs - 60_000
    && resetAtMs - nowMs <= durationMs * 1.5;

  const windowMode: QuotaWindowMode = hasAnchoredReset ? 'fixed' : 'rolling';
  const cycleEndMs = hasAnchoredReset && resetAtMs !== undefined ? resetAtMs : nowMs;
  const cycleStartMs = cycleEndMs - durationMs;
  const semanticGroup: QuotaWindowSemanticGroup = modelScope.kind === 'family' ? 'model' : 'standard';

  return {
    rowIndex,
    label: row.label,
    windowTitle: row.windowLabel || row.label,
    groupLabel: row.groupLabel,
    groupDescription: row.groupDescription,
    detail: row.detail,
    kind,
    semanticGroup,
    windowMode,
    durationSeconds,
    cycleStartMs,
    cycleEndMs,
    resetAtMs,
    resetText: row.reset,
    remainingPercent,
    usedPercent,
    quotaAvailable: row.quotaAvailable,
    modelScope,
  };
}

export function buildQuotaWindowRanges(
  definition: QuotaWindowDefinition,
  nowMs = Date.now(),
): {
  current: { fromMs: number; toMs: number } | null;
  previous: { period: QuotaWindowPreviousPeriod; fromMs: number; toMs: number } | null;
} {
  if (definition.windowMode === 'non_window') {
    return { current: null, previous: null };
  }

  if (definition.windowMode === 'total') {
    return {
      current: { fromMs: 1_000, toMs: Math.max(nowMs, 2_000) },
      previous: {
        period: 'recent_day',
        fromMs: Math.max(1_000, nowMs - DAY_SECONDS * 1000),
        toMs: Math.max(nowMs, 2_000),
      },
    };
  }

  if (definition.durationSeconds === null || definition.durationSeconds <= 0) {
    return { current: null, previous: null };
  }

  const durationMs = definition.durationSeconds * 1000;
  if (definition.windowMode === 'rolling') {
    return {
      current: { fromMs: nowMs - durationMs, toMs: nowMs },
      previous: {
        period: 'previous_equal_range',
        fromMs: nowMs - 2 * durationMs,
        toMs: nowMs - durationMs,
      },
    };
  }

  if (definition.cycleStartMs === null || definition.cycleEndMs === null) {
    return { current: null, previous: null };
  }

  const currentEndMs = Math.min(nowMs, definition.cycleEndMs);
  return {
    current: definition.cycleStartMs < currentEndMs
      ? { fromMs: definition.cycleStartMs, toMs: currentEndMs }
      : { fromMs: definition.cycleStartMs, toMs: definition.cycleStartMs + 1_000 },
    previous: {
      period: 'previous',
      fromMs: definition.cycleStartMs - durationMs,
      toMs: definition.cycleStartMs,
    },
  };
}

export function estimateWindowUsage(input: {
  usedPercent: number | null;
  current: Pick<WindowUsageMetrics, 'totalRequests' | 'totalTokens' | 'estimatedCost'> | null;
  previous?: Pick<WindowUsageMetrics, 'totalRequests' | 'totalTokens' | 'estimatedCost'> | null;
}): WindowUsageForecast | null {
  const { usedPercent, current, previous } = input;
  const currentHasUsage = Boolean(
    current
    && (current.totalRequests > 0 || current.totalTokens > 0 || current.estimatedCost > 0),
  );
  if (
    current
    && currentHasUsage
    && usedPercent !== null
    && Number.isFinite(usedPercent)
    && usedPercent > 0
    && usedPercent <= 100
  ) {
    const multiplier = 100 / usedPercent;
    const roundCost = (value: number) => Math.round(value * 100) / 100;
    const forecast: WindowUsageForecast = {
      requests: Math.max(current.totalRequests, Math.round(current.totalRequests * multiplier)),
      tokens: Math.max(current.totalTokens, Math.round(current.totalTokens * multiplier)),
      cost: Math.max(current.estimatedCost, roundCost(current.estimatedCost * multiplier)),
      basis: 'quota',
    };
    if (
      Number.isFinite(forecast.requests)
      && Number.isFinite(forecast.tokens)
      && Number.isFinite(forecast.cost)
    ) {
      return forecast;
    }
  }

  if (
    previous
    && (previous.totalRequests > 0 || previous.totalTokens > 0 || previous.estimatedCost > 0)
  ) {
    return {
      requests: previous.totalRequests,
      tokens: previous.totalTokens,
      cost: Math.round(previous.estimatedCost * 100) / 100,
      basis: 'previous',
    };
  }

  return null;
}

export function formatCompactUsageCount(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—';
  const abs = Math.abs(value);
  if (abs >= 1_000_000_000) return `${(value / 1_000_000_000).toFixed(1).replace(/\.0$/, '')}B`;
  if (abs >= 1_000_000) return `${(value / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
  if (abs >= 1_000) return `${(value / 1_000).toFixed(1).replace(/\.0$/, '')}K`;
  return String(Math.round(value));
}

export function formatWindowUsd(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—';
  if (value === 0) return '$0.00';
  if (value > 0 && value < 0.01) return `$${value.toFixed(4)}`;
  return `$${value.toFixed(2)}`;
}

export function formatInlineWindowUsage(metrics: {
  cost: number;
  tokens: number;
  requests: number;
  priced?: boolean;
}): string {
  const showCost = metrics.priced !== false || metrics.cost > 0;
  if (showCost) {
    return `${formatWindowUsd(metrics.cost)} / ${formatCompactUsageCount(metrics.tokens)}`;
  }
  return `${formatCompactUsageCount(metrics.tokens)} tok`;
}

export function formatWindowTimeRange(
  fromMs: number | null | undefined,
  toMs: number | null | undefined,
  locale: string,
): string {
  if (!fromMs || !toMs || !Number.isFinite(fromMs) || !Number.isFinite(toMs) || fromMs >= toMs) {
    return '—';
  }
  if (fromMs <= DAY_SECONDS * 1000) {
    return translate(locale as AppLocale, 'ui.credQuota.allRecordedTime');
  }
  const formatter = new Intl.DateTimeFormat(locale, {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
  return `${formatter.format(fromMs)} — ${formatter.format(toMs)}`;
}

// Concurrency-limited query runner and short-lived cache for window usage IPC calls.
let activeQueries = 0;
const pendingQueue: Array<() => void> = [];

function runLimited<T>(task: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const start = () => {
      activeQueries += 1;
      task().then(resolve, reject).finally(() => {
        activeQueries -= 1;
        const next = pendingQueue.shift();
        if (next) next();
      });
    };
    if (activeQueries < MAX_CONCURRENT_QUERIES) start();
    else pendingQueue.push(start);
  });
}

type CacheEntry<T> = { expiresAt: number; promise: Promise<T> };
const historyCache = new Map<string, CacheEntry<CredentialHistoryUsageSummary | null>>();
const rangeCache = new Map<string, CacheEntry<WindowUsageMetrics | null>>();
const pricingRangeCache = new Map<string, CacheEntry<UsagePricing | null>>();

export function clearCredentialWindowUsageCache(): void {
  historyCache.clear();
  rangeCache.clear();
  pricingRangeCache.clear();
}

function parseTimelineBounds(timeline: UsageOverview['timeline']): {
  firstSeenMs: number | null;
  lastSeenMs: number | null;
} {
  if (!Array.isArray(timeline) || timeline.length === 0) {
    return { firstSeenMs: null, lastSeenMs: null };
  }
  const parseHour = (hour: string, endOfHour: boolean): number | null => {
    const match = hour.match(/^(\d{4})-(\d{2})-(\d{2})-(\d{2})$/);
    if (!match) return null;
    const ms = new Date(
      Number(match[1]),
      Number(match[2]) - 1,
      Number(match[3]),
      Number(match[4]),
      endOfHour ? 59 : 0,
      endOfHour ? 59 : 0,
    ).getTime();
    return Number.isFinite(ms) ? ms : null;
  };
  return {
    firstSeenMs: parseHour(timeline[0].hour, false),
    lastSeenMs: parseHour(timeline[timeline.length - 1].hour, true),
  };
}

export function loadCredentialHistoryUsage(
  file: AuthFile,
  force = false,
): Promise<CredentialHistoryUsageSummary | null> {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) return Promise.resolve(null);
  const now = Date.now();
  const cached = historyCache.get(authIndex);
  if (!force && cached && cached.expiresAt > now) return cached.promise;

  const promise = runLimited(async (): Promise<CredentialHistoryUsageSummary | null> => {
    try {
      const overview = await getUsageOverview({
        query: { upstream: `auth:${authIndex}` },
      });
      if (!overview || typeof overview.totalRequests !== 'number') return null;
      const completed = overview.successCount + overview.failureCount;
      const bounds = parseTimelineBounds(overview.timeline);
      return {
        authIndex,
        totalRequests: overview.totalRequests,
        successCount: overview.successCount,
        failureCount: overview.failureCount,
        totalTokens: overview.totalTokens,
        estimatedCost: overview.estimatedCost,
        pricedRequests: overview.pricedRequests,
        successRate: completed > 0 ? overview.successRate : null,
        firstSeenMs: bounds.firstSeenMs,
        lastSeenMs: bounds.lastSeenMs,
      };
    } catch {
      return null;
    }
  });

  historyCache.set(authIndex, { expiresAt: now + CACHE_TTL_MS, promise });
  return promise;
}

function loadRangePricing(
  authIndex: string,
  bucketFrom: number,
  bucketTo: number,
  fromMs: number,
  toMs: number,
  force = false,
): Promise<UsagePricing | null> {
  const key = `${authIndex}::${bucketFrom}::${bucketTo}`;
  const now = Date.now();
  const cached = pricingRangeCache.get(key);
  if (!force && cached && cached.expiresAt > now) return cached.promise;

  const promise = runLimited(async (): Promise<UsagePricing | null> => {
    try {
      const start = new Date(fromMs).toISOString();
      const end = new Date(toMs).toISOString();
      const pricing = await getUsagePricing({ query: { upstream: `auth:${authIndex}`, start, end } });
      return pricing && Array.isArray(pricing.rows) ? pricing : null;
    } catch {
      return null;
    }
  });

  pricingRangeCache.set(key, { expiresAt: now + CACHE_TTL_MS, promise });
  return promise;
}

function serializeModelScopeKey(scope: QuotaWindowModelScope): string {
  switch (scope.kind) {
    case 'all':
      return 'all';
    case 'family':
      return `family:${scope.family}`;
    case 'channel':
      return `channel:${scope.role}:${scope.untaggedDefaultRole}`;
  }
}

function queryWindowRangeUsage(
  authIndex: string,
  fromMs: number,
  toMs: number,
  scope: QuotaWindowModelScope,
  force = false,
): Promise<WindowUsageMetrics | null> {
  const bucketFrom = Math.floor(fromMs / QUERY_BUCKET_MS) * QUERY_BUCKET_MS;
  const bucketTo = Math.ceil(toMs / QUERY_BUCKET_MS) * QUERY_BUCKET_MS;
  const scopeKey = serializeModelScopeKey(scope);
  const cacheKey = `${authIndex}::${bucketFrom}::${bucketTo}::${scopeKey}`;
  const now = Date.now();
  const cached = rangeCache.get(cacheKey);
  if (!force && cached && cached.expiresAt > now) return cached.promise;

  const promise = (async (): Promise<WindowUsageMetrics | null> => {
    try {
      if (scope.kind === 'family') {
        const pricing = await loadRangePricing(authIndex, bucketFrom, bucketTo, fromMs, toMs, force);
        if (!pricing) return null;
        const matchingRows = pricing.rows.filter((row) => matchesModelScope(row.model, scope));
        const totalRequests = matchingRows.reduce((sum, row) => sum + row.requests, 0);
        const totalTokens = matchingRows.reduce((sum, row) => sum + row.totalTokens, 0);
        const estimatedCost = matchingRows.reduce((sum, row) => sum + row.estimatedCost, 0);
        const pricedRequests = matchingRows.reduce(
          (sum, row) => sum + (row.price ? row.requests : 0),
          0,
        );
        return {
          fromMs,
          toMs,
          matched: totalRequests > 0 || totalTokens > 0 || estimatedCost > 0,
          totalRequests,
          successCount: totalRequests,
          failureCount: 0,
          totalTokens,
          estimatedCost,
          pricedRequests,
          successRate: totalRequests > 0 ? 100 : null,
        };
      }

      if (scope.kind === 'channel') {
        const pricing = await loadRangePricing(authIndex, bucketFrom, bucketTo, fromMs, toMs, force);
        if (!pricing) return null;
        let totalRequests = 0;
        let totalTokens = 0;
        let estimatedCost = 0;
        let pricedRequests = 0;
        for (const row of pricing.rows) {
          if (row.requests <= 0 && row.totalTokens <= 0 && row.estimatedCost <= 0) continue;
          const tiers = Array.isArray(row.tierBreakdown) && row.tierBreakdown.length > 0
            ? row.tierBreakdown
            : [{
                tier: '',
                requests: row.requests,
                totalTokens: row.totalTokens,
                estimatedCost: row.estimatedCost,
                pricedRequests: row.price ? row.requests : 0,
              }];
          for (const tb of tiers) {
            if (!matchesChannelScope(row.model, tb.tier, scope)) continue;
            totalRequests += tb.requests;
            totalTokens += tb.totalTokens;
            estimatedCost += tb.estimatedCost;
            pricedRequests += tb.pricedRequests;
          }
        }
        return {
          fromMs,
          toMs,
          matched: totalRequests > 0 || totalTokens > 0 || estimatedCost > 0,
          totalRequests,
          successCount: totalRequests,
          failureCount: 0,
          totalTokens,
          estimatedCost,
          pricedRequests,
          successRate: totalRequests > 0 ? 100 : null,
        };
      }

      return await runLimited(async (): Promise<WindowUsageMetrics | null> => {
        const start = new Date(fromMs).toISOString();
        const end = new Date(toMs).toISOString();
        const upstream = `auth:${authIndex}`;
        const overview = await getUsageOverview({ query: { upstream, start, end } });
        if (!overview || typeof overview.totalRequests !== 'number') return null;
        const completed = overview.successCount + overview.failureCount;
        return {
          fromMs,
          toMs,
          matched: overview.totalRequests > 0 || overview.totalTokens > 0 || overview.estimatedCost > 0,
          totalRequests: overview.totalRequests,
          successCount: overview.successCount,
          failureCount: overview.failureCount,
          totalTokens: overview.totalTokens,
          estimatedCost: overview.estimatedCost,
          pricedRequests: overview.pricedRequests,
          successRate: completed > 0 ? overview.successRate : null,
        };
      });
    } catch {
      return null;
    }
  })();

  rangeCache.set(cacheKey, { expiresAt: now + CACHE_TTL_MS, promise });
  return promise;
}

export async function loadCredentialQuotaWindowUsage(
  file: AuthFile,
  quota: QuotaState,
  options: { includePrevious?: boolean; force?: boolean; nowMs?: number } = {},
): Promise<Map<number, QuotaWindowUsageEntry>> {
  const result = new Map<number, QuotaWindowUsageEntry>();
  if (quota.status !== 'success' || quota.rows.length === 0) return result;
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  const provider = quotaProviderForFile(file);
  const nowMs = (options.nowMs ?? Date.now()) + (quota.serverTimeOffsetMs ?? 0);
  const includePrevious = options.includePrevious ?? false;
  const force = options.force ?? false;

  const entries = await Promise.all(
    quota.rows.map(async (row, index): Promise<[number, QuotaWindowUsageEntry]> => {
      const definition = inferQuotaWindowDefinition(row, index, provider, nowMs, quota.rows);
      if (!authIndex || definition.windowMode === 'non_window') {
        return [
          index,
          {
            definition,
            current: null,
            previous: null,
            previousPeriod: null,
            forecast: null,
          },
        ];
      }

      const ranges = buildQuotaWindowRanges(definition, nowMs);
      const needPrevious = includePrevious || (definition.windowMode !== 'total' && (definition.usedPercent ?? 0) <= 0);
      const [current, previous] = await Promise.all([
        ranges.current
          ? queryWindowRangeUsage(authIndex, ranges.current.fromMs, ranges.current.toMs, definition.modelScope, force)
          : Promise.resolve(null),
        needPrevious && ranges.previous
          ? queryWindowRangeUsage(authIndex, ranges.previous.fromMs, ranges.previous.toMs, definition.modelScope, force)
          : Promise.resolve(null),
      ]);

      const forecast = estimateWindowUsage({
        usedPercent: definition.usedPercent,
        current,
        previous: definition.windowMode === 'total' ? null : previous,
      });

      return [
        index,
        {
          definition,
          current,
          previous,
          previousPeriod: ranges.previous?.period ?? null,
          forecast,
        },
      ];
    }),
  );

  for (const [index, entry] of entries) {
    result.set(index, entry);
  }
  return result;
}

export function useCredentialQuotaUsage(
  files: readonly AuthFile[],
  quotas: Record<string, QuotaState>,
  options: { includeHistory?: boolean } = {},
) {
  const includeHistory = options.includeHistory ?? true;
  const [historyByKey, setHistoryByKey] = useState<Record<string, CredentialHistoryUsageSummary | null>>({});
  const [windowsByKey, setWindowsByKey] = useState<Record<string, Map<number, QuotaWindowUsageEntry>>>({});
  const [refreshNonce, setRefreshNonce] = useState(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const refreshUsage = useCallback(() => {
    clearCredentialWindowUsageCache();
    setRefreshNonce((current) => current + 1);
  }, []);

  const latestInputsRef = useRef({ files, quotas });
  latestInputsRef.current = { files, quotas };

  const fileSignature = useMemo(
    () => files.map((file) => {
      const key = quotaKey(file);
      const q = quotas[key];
      return `${key}:${q?.status ?? 'idle'}:${q?.fetchedAt ?? 0}:${q?.rows.length ?? 0}`;
    }).join('|'),
    [files, quotas],
  );

  useEffect(() => {
    let cancelled = false;
    const force = refreshNonce > 0;
    const { files: currentFiles, quotas: currentQuotas } = latestInputsRef.current;

    void (async () => {
      if (includeHistory && currentFiles.length > 0) {
        const histories = await Promise.all(
          currentFiles.map(async (file) => [quotaKey(file), await loadCredentialHistoryUsage(file, force)] as const),
        );
        if (!cancelled && mountedRef.current) {
          setHistoryByKey((current) => {
            let changed = false;
            const next = { ...current };
            for (const [key, summary] of histories) {
              if (summary && current[key] !== summary) {
                const prev = current[key];
                if (
                  !prev
                  || prev.totalRequests !== summary.totalRequests
                  || prev.totalTokens !== summary.totalTokens
                  || prev.estimatedCost !== summary.estimatedCost
                ) {
                  next[key] = summary;
                  changed = true;
                }
              }
            }
            return changed ? next : current;
          });
        }
      }

      const activeQuotaFiles = currentFiles.filter((file) => {
        const q = currentQuotas[quotaKey(file)];
        return q?.status === 'success' && q.rows.length > 0;
      });
      if (activeQuotaFiles.length > 0) {
        const windowMaps = await Promise.all(
          activeQuotaFiles.map(async (file) => {
            const key = quotaKey(file);
            const map = await loadCredentialQuotaWindowUsage(file, currentQuotas[key], {
              includePrevious: false,
              force,
            });
            return [key, map] as const;
          }),
        );
        if (!cancelled && mountedRef.current) {
          setWindowsByKey((current) => {
            const next = { ...current };
            for (const [key, map] of windowMaps) {
              next[key] = map;
            }
            return next;
          });
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [fileSignature, includeHistory, refreshNonce]);

  return {
    historyByKey,
    windowsByKey,
    refreshUsage,
  };
}
