import { afterEach, describe, expect, it, mock, spyOn } from 'bun:test';
import { managementApi } from '../src/services/managementApi';
import { loadQuota, quotaProviderForFile, quotaRowsFor } from '../src/services/quotaService';

const snapshot = {
  plan: { name: 'Token Plus', subscription: { expires_at_ms: 1798297200000 } },
  quota: {
    credit_buckets: [{
      type: 'subscription', total: '1600000000', remaining: '1200000000',
      resets_at_ms: 1797695400000,
    }, {
      type: 'topup', total: '1000', remaining: '0', expires_at_ms: 1797695400000,
    }, {
      type: 'invalid', total: '0', remaining: '0',
    }],
  },
};

afterEach(() => mock.restore());

describe('native Step Plan quota', () => {
  it('shows account-level credit buckets, including an empty top-up', () => {
    expect(quotaRowsFor('step-plan', snapshot, 'zh-CN')).toEqual([
      expect.objectContaining({ label: '月度包含额度', remainingPercent: 75, resetAtMs: 1797695400000, preserveDetail: true }),
      expect.objectContaining({ label: '附加积分', remainingPercent: 0, resetAtMs: undefined }),
    ]);
  });

  it('uses the existing native credential relay and its authorization placeholder', async () => {
    const post = spyOn(managementApi, 'post').mockResolvedValue({ status_code: 200, body: snapshot });
    const file = { provider: 'step-plan', auth_index: 'test-plan-index', name: 'step-plan-test.json' };
    expect(quotaProviderForFile(file)).toBe('step-plan');
    expect(await loadQuota(file, 'zh-CN')).toMatchObject({ status: 'success', plan: 'Token Plus', rows: [{ remainingPercent: 75 }, { remainingPercent: 0 }] });
    expect(post).toHaveBeenCalledWith('/requests/api-call', expect.objectContaining({
      url: 'https://api.stepfun.com/step_plan/v1/usage',
      authIndex: 'test-plan-index',
      method: 'GET',
      header: expect.objectContaining({ Authorization: 'Bearer $TOKEN$' }),
    }), expect.any(Object));
  });
});
