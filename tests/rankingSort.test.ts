import { describe, expect, test } from 'bun:test';
import { sortRankingEntries } from '../src/pages/ranking/rankingSort';
import type { RankingLeaderboardEntry } from '../src/types/ranking';

const entry = (rank: number, clientId: string, details: RankingLeaderboardEntry['details']): RankingLeaderboardEntry => ({
  rank, client_id: clientId, display_name: clientId, avatar_id: '1', metric: '0', details,
});

describe('client-side ranking sort', () => {
  test('keeps official order and ranks in official mode', () => {
    const entries = [entry(1, 'a', null), entry(2, 'b', null)];
    expect(sortRankingEntries(entries, 'official')).toEqual(entries);
  });

  test('sorts tokens descending and preserves the official rank', () => {
    const entries = [
      entry(1, 'a', { total_tokens: '100', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: null }),
      entry(2, 'b', { total_tokens: '300', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: null }),
    ];
    expect(sortRankingEntries(entries, 'tokens').map(item => [item.client_id, item.rank, item.official_rank])).toEqual([
      ['b', 1, 2],
      ['a', 2, 1],
    ]);
  });

  test('sorts latency ascending with missing values last', () => {
    const entries = [
      entry(1, 'a', { total_tokens: '1', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: null }),
      entry(2, 'b', { total_tokens: '1', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: '900' }),
      entry(3, 'c', { total_tokens: '1', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: '100' }),
    ];
    expect(sortRankingEntries(entries, 'latency').map(item => item.client_id)).toEqual(['c', 'b', 'a']);
  });

  test('uses competition ranks for ties', () => {
    const entries = [
      entry(1, 'a', { total_tokens: '100', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: null }),
      entry(2, 'b', { total_tokens: '100', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: null }),
      entry(3, 'c', { total_tokens: '50', request_count: '1', success_rate: '99', cache_read_rate: null, ttft_mean_ms: null, latency_mean_ms: null }),
    ];
    expect(sortRankingEntries(entries, 'tokens').map(item => item.rank)).toEqual([1, 1, 3]);
  });
});
