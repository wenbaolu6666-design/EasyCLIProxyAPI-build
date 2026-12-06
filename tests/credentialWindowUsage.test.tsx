import { describe, expect, it, spyOn } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { AuthFileDetailDrawer } from '../src/components/AuthFileDetailDrawer';
import { AuthFileQuotaPanel } from '../src/components/AuthFileQuotaPanel';
import { AuthFileUsageSummary } from '../src/components/AuthFileUsageSummary';
import { I18nProvider } from '../src/i18n';
import { QuotaCard } from '../src/pages/QuotaPage';
import * as usageService from '../src/services/usage';
import {
  buildQuotaWindowRanges,
  clearCredentialWindowUsageCache,
  DAY_SECONDS,
  estimateWindowUsage,
  FIVE_HOUR_SECONDS,
  formatCompactUsageCount,
  formatInlineWindowUsage,
  inferQuotaWindowDefinition,
  loadCredentialQuotaWindowUsage,
  matchesModelScope,
  MONTH_SECONDS,
  WEEK_SECONDS,
  type QuotaWindowUsageEntry,
} from '../src/services/credentialWindowUsage';

describe('credential window quota usage & forecast', () => {
  const fixedNowMs = Date.parse('2026-11-28T12:00:00Z');

  it('infers 5h, daily, weekly, monthly, model-scoped, and non-window credit definitions across locales', () => {
    const fiveHour = inferQuotaWindowDefinition(
      { label: '5 小时限额', remainingPercent: 72, resetAtMs: fixedNowMs + 7_200_000 },
      0,
      'codex',
      fixedNowMs,
    );
    expect(fiveHour.kind).toBe('five_hour');
    expect(fiveHour.durationSeconds).toBe(FIVE_HOUR_SECONDS);
    expect(fiveHour.windowMode).toBe('fixed');
    expect(fiveHour.semanticGroup).toBe('standard');
    expect(fiveHour.usedPercent).toBe(28);
    expect(fiveHour.cycleEndMs).toBe(fixedNowMs + 7_200_000);
    expect(fiveHour.cycleStartMs).toBe(fixedNowMs + 7_200_000 - FIVE_HOUR_SECONDS * 1000);

    const weekly = inferQuotaWindowDefinition(
      { label: 'Weekly limit', remainingPercent: 58, resetAtMs: fixedNowMs + 345_600_000 },
      1,
      'codex',
      fixedNowMs,
    );
    expect(weekly.kind).toBe('weekly');
    expect(weekly.durationSeconds).toBe(WEEK_SECONDS);
    expect(weekly.windowMode).toBe('fixed');

    const daily = inferQuotaWindowDefinition(
      { label: '每日限额', remainingPercent: 63, resetAtMs: fixedNowMs + 3_600_000 },
      0,
      'devin',
      fixedNowMs,
    );
    expect(daily.kind).toBe('daily');
    expect(daily.durationSeconds).toBe(DAY_SECONDS);

    const monthlyRolling = inferQuotaWindowDefinition(
      { label: '月度总额度', remainingPercent: 75 },
      0,
      'kimi',
      fixedNowMs,
    );
    expect(monthlyRolling.kind).toBe('monthly');
    expect(monthlyRolling.durationSeconds).toBe(MONTH_SECONDS);
    expect(monthlyRolling.windowMode).toBe('rolling');

    const modelScoped = inferQuotaWindowDefinition(
      {
        label: 'Gemini Models · 5h',
        groupLabel: 'Gemini Models',
        windowLabel: '5h',
        remainingPercent: 80,
        resetAtMs: fixedNowMs + 3_600_000,
      },
      0,
      'antigravity',
      fixedNowMs,
    );
    expect(modelScoped.semanticGroup).toBe('model');
    expect(modelScoped.modelScope).toEqual({
      kind: 'family',
      family: 'gemini',
      label: 'Gemini Models',
    });
    expect(matchesModelScope('gemini-3-pro', modelScoped.modelScope)).toBe(true);
    expect(matchesModelScope('claude-sonnet-4-6', modelScoped.modelScope)).toBe(false);

    const cloudCredits = inferQuotaWindowDefinition(
      {
        kind: 'cloud-credits',
        label: 'Cloud session credits',
        remainingPercent: 76.5,
        detail: 'Used $23.50 · Limit $100.00 · Remaining $76.50',
      },
      2,
      'claude',
      fixedNowMs,
    );
    expect(cloudCredits.windowMode).toBe('non_window');
    expect(cloudCredits.semanticGroup).toBe('other');
  });

  it('builds current and previous window intervals for fixed and rolling modes', () => {
    const fixedDef = inferQuotaWindowDefinition(
      { label: '5h', remainingPercent: 60, resetAtMs: fixedNowMs + 3_600_000 },
      0,
      'codex',
      fixedNowMs,
    );
    const fixedRanges = buildQuotaWindowRanges(fixedDef, fixedNowMs);
    expect(fixedRanges.current).toEqual({
      fromMs: fixedNowMs + 3_600_000 - 18_000_000,
      toMs: fixedNowMs,
    });
    expect(fixedRanges.previous).toEqual({
      period: 'previous',
      fromMs: fixedNowMs + 3_600_000 - 36_000_000,
      toMs: fixedNowMs + 3_600_000 - 18_000_000,
    });

    const rollingDef = inferQuotaWindowDefinition(
      { label: 'Weekly', remainingPercent: 40 },
      0,
      'kimi',
      fixedNowMs,
    );
    const rollingRanges = buildQuotaWindowRanges(rollingDef, fixedNowMs);
    expect(rollingRanges.current).toEqual({
      fromMs: fixedNowMs - WEEK_SECONDS * 1000,
      toMs: fixedNowMs,
    });
    expect(rollingRanges.previous).toEqual({
      period: 'previous_equal_range',
      fromMs: fixedNowMs - 2 * WEEK_SECONDS * 1000,
      toMs: fixedNowMs - WEEK_SECONDS * 1000,
    });
  });

  it('projects window forecast from used quota ratio or falls back to previous window actuals', () => {
    const quotaRatioForecast = estimateWindowUsage({
      usedPercent: 25,
      current: { totalRequests: 40, totalTokens: 1_500_000, estimatedCost: 4.25 },
      previous: { totalRequests: 120, totalTokens: 4_000_000, estimatedCost: 11.0 },
    });
    expect(quotaRatioForecast).toEqual({
      requests: 160,
      tokens: 6_000_000,
      cost: 17,
      basis: 'quota',
    });

    const previousFallback = estimateWindowUsage({
      usedPercent: 0,
      current: { totalRequests: 0, totalTokens: 0, estimatedCost: 0 },
      previous: { totalRequests: 95, totalTokens: 3_200_000, estimatedCost: 9.6 },
    });
    expect(previousFallback).toEqual({
      requests: 95,
      tokens: 3_200_000,
      cost: 9.6,
      basis: 'previous',
    });
  });

  it('renders inline per-window consumed cost/tokens and forecast on AuthFileQuotaPanel and QuotaCard', () => {
    const def = inferQuotaWindowDefinition(
      { label: '5h', remainingPercent: 72, resetAtMs: fixedNowMs + 7_200_000 },
      0,
      'codex',
      fixedNowMs,
    );
    const entry: QuotaWindowUsageEntry = {
      definition: def,
      current: {
        fromMs: fixedNowMs - 10_800_000,
        toMs: fixedNowMs,
        matched: true,
        totalRequests: 48,
        successCount: 47,
        failureCount: 1,
        totalTokens: 27_900_000,
        estimatedCost: 15.86,
        pricedRequests: 48,
        successRate: 97.9,
      },
      previous: null,
      previousPeriod: 'previous',
      forecast: {
        requests: 171,
        tokens: 99_600_000,
        cost: 56.64,
        basis: 'quota',
      },
    };
    const map = new Map([[0, entry]]);
    const quotaState = {
      status: 'success' as const,
      rows: [{ label: '5h', remainingPercent: 72, resetAtMs: fixedNowMs + 7_200_000 }],
    };

    const panelHtml = renderToStaticMarkup(
      <I18nProvider>
        <AuthFileQuotaPanel
          compact
          dense
          file={{ name: 'codex.json', provider: 'codex' }}
          quota={quotaState}
          windowUsage={map}
          disabled={false}
          onRefresh={() => {}}
        />
      </I18nProvider>,
    );
    expect(panelHtml).toContain('$15.86 / 27.9M');
    expect(panelHtml).toContain('$56.64 / 99.6M');
    expect(panelHtml).toContain('credential-quota-window-usage');

    const cardHtml = renderToStaticMarkup(
      <I18nProvider>
        <QuotaCard
          file={{ name: 'codex.json', provider: 'codex' }}
          quota={quotaState}
          windowUsage={map}
          onRefresh={() => {}}
        />
      </I18nProvider>,
    );
    expect(cardHtml).toContain('$15.86 / 27.9M');
    expect(cardHtml).toContain('$56.64 / 99.6M');
  });

  it('enriches AuthFileUsageSummary with historical tokens and cost when available', () => {
    const html = renderToStaticMarkup(
      <I18nProvider>
        <AuthFileUsageSummary
          file={{ success: 368, failed: 2 }}
          history={{
            authIndex: 'mock-codex-1',
            totalRequests: 370,
            successCount: 368,
            failureCount: 2,
            totalTokens: 52_900_000,
            estimatedCost: 22.45,
            pricedRequests: 370,
            successRate: 99.5,
            firstSeenMs: fixedNowMs - 86_400_000,
            lastSeenMs: fixedNowMs,
          }}
        />
      </I18nProvider>,
    );
    expect(html).toContain('52.9M');
    expect(html).toContain('$22.45');
    expect(formatCompactUsageCount(1_250_000)).toBe('1.3M');
    expect(formatInlineWindowUsage({ cost: 2.2, tokens: 52_700_000, requests: 12 })).toBe('$2.20 / 52.7M');
  });

  it('isolates campaign, subscription, and research usage on single-card multi-pool credentials while preserving all three detail cards', async () => {
    clearCredentialWindowUsageCache();
    const rows = [
      { label: '活动额度（7天）', remainingPercent: 99, resetAtMs: fixedNowMs + 14_400_000 },
      { label: '月度订阅额度', remainingPercent: 67, resetAtMs: fixedNowMs + 12 * DAY_SECONDS * 1000 },
      { label: '科研专属额度', remainingPercent: 99 },
      { label: '开放平台现金余额', remainingPercent: null, detail: '¥99.87' },
    ];

    const defs = rows.map((row, idx) => inferQuotaWindowDefinition(row, idx, 'plugin', fixedNowMs, rows));
    expect(defs[0].windowMode).toBe('fixed');
    expect(defs[0].semanticGroup).toBe('standard');
    expect(defs[0].modelScope).toEqual({ kind: 'channel', role: 'campaign', untaggedDefaultRole: 'campaign' });

    expect(defs[1].windowMode).toBe('fixed');
    expect(defs[1].semanticGroup).toBe('standard');
    expect(defs[1].modelScope).toEqual({ kind: 'channel', role: 'subscription', untaggedDefaultRole: 'campaign' });

    expect(defs[2].windowMode).toBe('total');
    expect(defs[2].semanticGroup).toBe('standard');
    expect(defs[2].modelScope).toEqual({ kind: 'channel', role: 'research', untaggedDefaultRole: 'campaign' });

    expect(defs[3].windowMode).toBe('non_window');
    expect(defs[3].semanticGroup).toBe('other');

    const pricingSpy = spyOn(usageService, 'getUsagePricing').mockResolvedValue({
      totalCost: 2.15,
      totalRequests: 17,
      pricedRequests: 17,
      savedPrices: 2,
      rows: [
        {
          model: 'step-plan/step-5',
          requests: 11,
          inputTokens: 150_000,
          outputTokens: 156_000,
          cacheReadTokens: 0,
          cacheCreationTokens: 0,
          totalTokens: 306_000,
          estimatedCost: 1.5,
          price: null,
          tierBreakdown: [
            { tier: '', requests: 4, totalTokens: 100_000, estimatedCost: 0.5, pricedRequests: 4 },
            { tier: 'campaign', requests: 5, totalTokens: 150_000, estimatedCost: 0.75, pricedRequests: 5 },
            { tier: 'subscription', requests: 2, totalTokens: 56_000, estimatedCost: 0.25, pricedRequests: 2 },
          ],
        },
        {
          model: 'step-plan/step-5-research',
          requests: 6,
          inputTokens: 104_000,
          outputTokens: 140_000,
          cacheReadTokens: 0,
          cacheCreationTokens: 0,
          totalTokens: 244_000,
          estimatedCost: 0.65,
          price: null,
          tierBreakdown: [
            { tier: 'research', requests: 6, totalTokens: 244_000, estimatedCost: 0.65, pricedRequests: 6 },
          ],
        },
      ],
    });

    try {
      const usageMap = await loadCredentialQuotaWindowUsage(
        { name: 'step-plan.json', provider: 'step-plan-oauth', supports_quota: true, auth_index: 'eb47f86e8cfafe83' },
        { status: 'success', rows },
        { includePrevious: true, force: true, nowMs: fixedNowMs },
      );

      // Campaign gets explicit 'campaign' (150K) + legacy untagged '' (100K) = 250K, zero research leakage
      expect(usageMap.get(0)?.current?.totalTokens).toBe(250_000);
      expect(usageMap.get(0)?.current?.estimatedCost).toBeCloseTo(1.25, 5);

      // Subscription gets ONLY explicit 'subscription' (56K), zero campaign or research leakage
      expect(usageMap.get(1)?.current?.totalTokens).toBe(56_000);
      expect(usageMap.get(1)?.current?.estimatedCost).toBeCloseTo(0.25, 5);

      // Research gets ONLY 'step-5-research' (244K), and has total-pool forecast
      expect(usageMap.get(2)?.current?.totalTokens).toBe(244_000);
      expect(usageMap.get(2)?.current?.estimatedCost).toBeCloseTo(0.65, 5);
      expect(usageMap.get(2)?.previousPeriod).toBe('recent_day');
      expect(usageMap.get(2)?.forecast?.tokens).toBe(24_400_000);

      // Informational summary row stays non_window without usage stats
      expect(usageMap.get(3)?.current).toBeNull();

      // Render AuthFileDetailDrawer to verify all 3 big comparison cards appear
      const drawerHtml = renderToStaticMarkup(
        <I18nProvider>
          <AuthFileDetailDrawer
            id="test-step-drawer"
            file={{ name: 'step-plan.json', provider: 'step-plan-oauth', supports_quota: true, auth_index: 'eb47f86e8cfafe83' }}
            providerLabel="Step Plan"
            iconNode={null}
            quota={{ status: 'success', rows }}
            initialTab="quota"
            initialWindows={usageMap}
            receivedAtMs={fixedNowMs}
            busy={false}
            copied={false}
            needsSignIn={false}
            signingIn={false}
            canSignIn={false}
            resettingCooldown={false}
            onClose={() => {}}
            onRefreshQuota={() => {}}
            onCopy={() => {}}
          />
        </I18nProvider>,
      );
      const compareGrids = drawerHtml.match(/cred-quota-compare-grid/g) ?? [];
      expect(compareGrids.length).toBe(3);
    } finally {
      pricingSpy.mockRestore();
      clearCredentialWindowUsageCache();
    }
  });
});
