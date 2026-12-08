import type { RankingLeaderboardEntry } from '../../types/ranking';

export type RankingSortMode = 'official' | 'tokens' | 'requests' | 'success' | 'cache' | 'ttft' | 'latency';

const integer = (value: string | null | undefined): bigint => {
  try { return BigInt(value ?? '0'); } catch { return 0n; }
};

const decimal = (value: string | null | undefined): number | null => {
  if (value === null || value === undefined || value.trim() === '') return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
};

const compareValues = (left: RankingLeaderboardEntry, right: RankingLeaderboardEntry, mode: Exclude<RankingSortMode, 'official'>): number => {
  if (mode === 'tokens') {
    const a = integer(left.details?.total_tokens), b = integer(right.details?.total_tokens);
    return a === b ? 0 : a > b ? -1 : 1;
  }
  if (mode === 'requests') {
    const a = integer(left.details?.request_count), b = integer(right.details?.request_count);
    return a === b ? 0 : a > b ? -1 : 1;
  }
  const a = decimal(mode === 'success' ? left.details?.success_rate
    : mode === 'cache' ? left.details?.cache_read_rate
      : mode === 'ttft' ? left.details?.ttft_mean_ms
        : left.details?.latency_mean_ms);
  const b = decimal(mode === 'success' ? right.details?.success_rate
    : mode === 'cache' ? right.details?.cache_read_rate
      : mode === 'ttft' ? right.details?.ttft_mean_ms
        : right.details?.latency_mean_ms);
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  if (a === b) return 0;
  const ascending = mode === 'ttft' || mode === 'latency';
  return ascending ? (a < b ? -1 : 1) : (a > b ? -1 : 1);
};

export function sortRankingEntries(entries: readonly RankingLeaderboardEntry[], mode: RankingSortMode): RankingLeaderboardEntry[] {
  if (mode === 'official') return [...entries];
  const sorted = [...entries].sort((left, right) => compareValues(left, right, mode) || left.rank - right.rank);
  let previous: RankingLeaderboardEntry | null = null;
  let rank = 0;
  return sorted.map((entry, index) => {
    if (previous === null || compareValues(previous, entry, mode) !== 0) rank = index + 1;
    previous = entry;
    return { ...entry, rank, official_rank: entry.official_rank ?? entry.rank };
  });
}
