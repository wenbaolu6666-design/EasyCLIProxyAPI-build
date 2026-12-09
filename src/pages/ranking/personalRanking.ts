import type {
  RankingBoard,
  RankingLeaderboardEntry,
  RankingLeaderboardResponse,
  RankingLocalMetrics,
  RankingPeriod,
  RankingPersonalMode,
  RankingStatus,
} from '../../types/ranking';
import { usagePreferences } from '../../services/usagePreferences';

const PERSONAL_MODE_KEY = 'cpa-gui.usage-ranking-personal-mode.v1';

export function loadPersonalMode(): RankingPersonalMode {
  const saved = usagePreferences.getItem(PERSONAL_MODE_KEY);
  return saved === 'official' || saved === 'local-filtered' ? saved : 'local-all';
}

export function savePersonalMode(mode: RankingPersonalMode) {
  usagePreferences.setItem(PERSONAL_MODE_KEY, mode);
}

const clamp = (value: number, min = 0, max = 1) => Math.min(max, Math.max(min, value));

export function wilsonLowerBound(success: number, requests: number): number {
  if (requests <= 0) return 0;
  const z = 1.959963984540054;
  const p = clamp(success / requests);
  const denominator = 1 + (z * z) / requests;
  const center = p + (z * z) / (2 * requests);
  const margin = z * Math.sqrt((p * (1 - p) + (z * z) / (4 * requests)) / requests);
  return clamp((center - margin) / denominator);
}

const median = (values: number[]): number | null => {
  const sorted = values.filter(Number.isFinite).sort((a, b) => a - b);
  if (!sorted.length) return null;
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
};

const numberOrNull = (value: string | null | undefined): number | null => {
  if (value === null || value === undefined || value.trim() === '') return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
};

const speedScore = (observed: number | null, expected: number | null, samples: number): number => {
  if (observed === null || expected === null || observed <= 0 || expected <= 0) return 0.5;
  const sampleConfidence = samples / (samples + 30);
  const weight = sampleConfidence * 0.25;
  const oe = weight * (observed / expected) + (1 - weight);
  return 1 / (1 + oe);
};

export function computeLocalOverallScore(
  metrics: RankingLocalMetrics,
  entries: readonly RankingLeaderboardEntry[],
  period: RankingPeriod,
): number {
  const totalTokens = numberOrNull(metrics.total_tokens) ?? 0;
  const requests = numberOrNull(metrics.request_count) ?? 0;
  const successes = numberOrNull(metrics.success_count) ?? 0;
  const input = numberOrNull(metrics.input_tokens) ?? 0;
  const output = numberOrNull(metrics.output_tokens) ?? 0;
  const cacheRead = numberOrNull(metrics.cache_read_tokens) ?? 0;
  const workValues = entries.map((entry) => numberOrNull(entry.details?.total_tokens) ?? 0).sort((a, b) => b - a);
  const floor = period === 'week' ? 250_000_000 : period === 'month' ? 600_000_000 : period === 'year' || period === 'all' ? 800_000_000 : 80_000_000;
  const winsorized = workValues.length > 1 ? Math.min(workValues[0], workValues[1] * 4) : workValues[0] ?? 0;
  const workRef = Math.max(floor, winsorized);
  const usage = totalTokens > 0 && workRef > 0
    ? totalTokens >= workRef ? 1 : Math.log1p(500 * totalTokens / workRef) / Math.log1p(501)
    : 0;
  const wilson = wilsonLowerBound(successes, requests);
  const reliability = 0.4 * wilson + 0.6 / (1 + (1 - wilson) / 0.05);
  const peerTTFT = median(entries.map((entry) => numberOrNull(entry.details?.ttft_mean_ms)).filter((value): value is number => value !== null));
  const peerLatency = median(entries.map((entry) => numberOrNull(entry.details?.latency_mean_ms)).filter((value): value is number => value !== null));
  const ttft = numberOrNull(metrics.ttft_mean_ms);
  const latency = numberOrNull(metrics.latency_mean_ms);
  const speed = 0.7 * speedScore(ttft, peerTTFT, numberOrNull(metrics.ttft_samples) ?? 0)
    + 0.3 * speedScore(latency, peerLatency, numberOrNull(metrics.latency_samples) ?? 0);
  let cache = 0;
  if (input > 0) {
    const averageInput = input / Math.max(1, requests);
    const outputToInput = output / input;
    const expected = 0.94 * (averageInput / (averageInput + 8000)) / (1 + 4 * outputToInput);
    const observed = (cacheRead + 500_000 * expected) / (input + 500_000);
    const missRatio = (1 - observed) / Math.max(0.02, 1 - expected);
    cache = 1 / (1 + missRatio);
  }
  const maturity = (successes / (successes + 60)) * (totalTokens / (totalTokens + 3_000_000));
  const guard = wilson < 0.65 ? Math.pow(wilson / 0.65, 0.85) : 1;
  return Math.round(clamp(guard * (40 * usage + 28 * maturity * reliability + 18 * maturity * speed + 14 * maturity * cache), 0, 100) * 100) / 100;
}

const localMetric = (metrics: RankingLocalMetrics, board: RankingBoard, entries: readonly RankingLeaderboardEntry[], period: RankingPeriod): number | null => {
  if (board === 'overall') return computeLocalOverallScore(metrics, entries, period);
  if (board === 'usage') return numberOrNull(metrics.total_tokens);
  if (board === 'cost') return numberOrNull(metrics.cost_usd);
  if (board === 'cache') return numberOrNull(metrics.cache_read_rate);
  if (board === 'success') return Math.round(wilsonLowerBound(numberOrNull(metrics.success_count) ?? 0, numberOrNull(metrics.request_count) ?? 0) * 10000) / 100;
  return numberOrNull(metrics.ttft_mean_ms);
};

const officialMetric = (entry: RankingLeaderboardEntry): number | null => numberOrNull(entry.metric);

const better = (candidate: number | null, current: number | null, board: RankingBoard): boolean => {
  if (candidate === null) return false;
  if (current === null) return true;
  return board === 'ttft' ? candidate < current : candidate > current;
};

export function applyPersonalRanking(
  leaderboard: RankingLeaderboardResponse,
  metrics: RankingLocalMetrics,
  seat?: RankingStatus | null,
): RankingLeaderboardResponse {
  const clientId = leaderboard.my_client_id || seat?.client_id;
  if (!clientId) return leaderboard;
  const officialEntry = leaderboard.entries.find((entry) => entry.client_id === clientId) ?? leaderboard.my_entry ?? null;
  const metric = localMetric(metrics, leaderboard.board, leaderboard.entries, leaderboard.period);
  let rank = 1;
  for (const entry of leaderboard.entries) {
    if (entry.client_id === clientId) continue;
    if (better(officialMetric(entry), metric, leaderboard.board)) rank += 1;
  }
  const personalEntry: RankingLeaderboardEntry = {
    ...(officialEntry ?? {
      client_id: clientId,
      display_name: seat?.display_name ?? '',
      avatar_id: seat?.avatar_id ?? '1',
      avatar_url: seat?.avatar_url ?? null,
      metric: '0',
    }),
    reporting_clients: [...new Set([...(officialEntry?.reporting_clients ?? []), 'easy-cliproxyapi'])],
    rank,
    metric: metric === null ? '—' : leaderboard.board === 'usage' ? metrics.total_tokens : metric.toFixed(2),
    details: {
      total_tokens: metrics.total_tokens,
      request_count: metrics.request_count,
      success_rate: metrics.success_rate,
      cache_read_rate: metrics.cache_read_rate,
      ttft_mean_ms: metrics.ttft_mean_ms,
      latency_mean_ms: metrics.latency_mean_ms,
    },
  };
  const listed = leaderboard.entries.some((entry) => entry.client_id === clientId);
  const otherEntries = leaderboard.entries.filter((entry) => entry.client_id !== clientId);
  const insertIndex = Math.min(Math.max(rank - 1, 0), otherEntries.length);
  const entries = [
    ...otherEntries.slice(0, insertIndex),
    personalEntry,
    ...otherEntries.slice(insertIndex),
  ];
  return {
    ...leaderboard,
    my_client_id: clientId,
    entries,
    my_entry: personalEntry,
    total_entries: listed ? leaderboard.total_entries : leaderboard.total_entries + 1,
  };
}
