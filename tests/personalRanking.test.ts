import { describe, expect, test } from 'bun:test';
import { applyPersonalRanking, computeLocalOverallScore, wilsonLowerBound } from '../src/pages/ranking/personalRanking';
import type { RankingLeaderboardResponse, RankingLocalMetrics } from '../src/types/ranking';

const metrics: RankingLocalMetrics = {
  period: 'today', mode: 'filtered', start: '', end: '', total_tokens: '445642905', input_tokens: '444982119',
  output_tokens: '660786', cache_read_tokens: '431810560', cache_write_tokens: '0', reasoning_tokens: '218520',
  request_count: '1506', success_count: '1490', success_rate: '98.94', cache_read_rate: '97.04',
  ttft_mean_ms: '1200', ttft_samples: '1400', latency_mean_ms: '15000', latency_samples: '1450',
  cost_usd: '12.34', cost_complete: true, matched_models: 3, total_models: 4,
  excluded_tokens: '1000', excluded_requests: '2',
};

const leaderboard: RankingLeaderboardResponse = {
  board: 'usage', period: 'today', start: '2026-12-08', end: '2026-12-09', generated_at: '', my_client_id: '27',
  my_entry: { rank: 80, client_id: '27', display_name: 'me', avatar_id: '1', metric: '1000', reporting_clients: ['easy-cliproxyapi'] },
  entries: [
    { rank: 1, client_id: '1', display_name: 'top', avatar_id: '1', metric: '1000000000' },
    { rank: 80, client_id: '27', display_name: 'me', avatar_id: '1', metric: '1000', reporting_clients: ['easy-cliproxyapi'] },
  ],
  total_entries: 2,
};

describe('personal local ranking', () => {
  test('computes Wilson lower bound and bounded overall estimate', () => {
    expect(wilsonLowerBound(0, 0)).toBe(0);
    expect(wilsonLowerBound(99, 100)).toBeGreaterThan(0.9);
    const score = computeLocalOverallScore(metrics, leaderboard.entries, 'today');
    expect(score).toBeGreaterThanOrEqual(0);
    expect(score).toBeLessThanOrEqual(100);
  });

  test('changes only the current user entry and recalculates rank', () => {
    const result = applyPersonalRanking(leaderboard, metrics);
    expect(result.entries[0]).toEqual(leaderboard.entries[0]);
    expect(result.entries[1].client_id).toBe('27');
    expect(result.entries[1].metric).toBe('445642905');
    expect(result.entries[1].rank).toBe(2);
    expect(result.entries[1].reporting_clients).toEqual(['easy-cliproxyapi']);
    expect(result.my_entry?.rank).toBe(2);
  });

  test('moves the current user row to the recalculated position without reordering others', () => {
    const middle = { rank: 2, client_id: '2', display_name: 'middle', avatar_id: '1', metric: '400000000' };
    const source = {
      ...leaderboard,
      entries: [leaderboard.entries[0], leaderboard.entries[1], middle],
      total_entries: 3,
    };
    const result = applyPersonalRanking(source, metrics);
    expect(result.entries.map((entry) => entry.client_id)).toEqual(['1', '27', '2']);
    expect(result.entries[0]).toEqual(source.entries[0]);
    expect(result.entries[2]).toEqual(middle);
  });

  test('appends the current user at the end when not listed', () => {
    const source = { ...leaderboard, entries: [leaderboard.entries[0]], my_entry: null };
    const result = applyPersonalRanking(source, metrics);
    expect(result.entries).toHaveLength(2);
    expect(result.entries[1].client_id).toBe('27');
    expect(result.entries[1].rank).toBe(2);
    expect(result.my_entry?.reporting_clients).toContain('easy-cliproxyapi');
  });

  test('replaces the self values on every board with the supplied local totals, preserving peers', () => {
    for (const board of ['overall', 'usage', 'cost', 'cache', 'ttft', 'success'] as const) {
      const source = { ...leaderboard, board };
      const result = applyPersonalRanking(source, metrics);
      expect(result.my_entry?.details).toEqual({
        total_tokens: metrics.total_tokens, request_count: metrics.request_count,
        success_rate: metrics.success_rate, cache_read_rate: metrics.cache_read_rate,
        ttft_mean_ms: metrics.ttft_mean_ms, latency_mean_ms: metrics.latency_mean_ms,
      });
      expect(result.entries.find(entry => entry.client_id === '1')).toBe(source.entries[0]);
    }
  });
});
