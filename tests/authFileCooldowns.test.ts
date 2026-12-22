import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { authFileCooldownResetIndex, resetAuthFileCooldown } from '../src/services/authFiles';
import { authFileStillCooling, clearAuthFileCooldown, type CooldownClearApi } from '../src/services/authFileCooldown';
import {
  cooldownReasonKey,
  cooldownRemainingSeconds,
  normalizeAuthFileCooldowns,
  summarizeAuthFileCooldowns,
} from '../src/services/authFileHealth';

describe('credential cooldown reset', () => {
  let originalWindow: PropertyDescriptor | undefined;
  beforeEach(() => {
    originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
    Object.defineProperty(globalThis, 'window', { value: {}, writable: true, configurable: true });
  });
  afterEach(() => {
    clearMocks();
    if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
    else Reflect.deleteProperty(globalThis, 'window');
  });

  it('uses only an auth index and accepts runtime and disabled credentials', () => {
    expect(authFileCooldownResetIndex({ auth_index: ' auth-one ', disabled: true })).toBe('auth-one');
    expect(authFileCooldownResetIndex({ authIndex: 0, runtime_only: true })).toBe('0');
    expect(authFileCooldownResetIndex({ auth_index: 'runtime-key', account_type: 'api_key' })).toBe('runtime-key');
    expect(authFileCooldownResetIndex({ auth_index: null, authIndex: 'alias' })).toBe('alias');
    expect(authFileCooldownResetIndex({ name: 'file.json', id: 'auth-id' })).toBeUndefined();
    for (const auth_index of [undefined, null, '', ' ', {}, [], true, NaN, Infinity, -1, 1.5]) {
      expect(authFileCooldownResetIndex({ auth_index })).toBeUndefined();
    }
  });

  it('posts a raw auth_index operation through the v8 management bridge', async () => {
    const requests: unknown[] = [];
    mockIPC((command, args) => {
      expect(command).toBe('management_request');
      requests.push(args?.request);
      return { status: 'ok', auth_index: 'auth-one', models: ['model-a', 'model-b'] };
    });
    expect(await resetAuthFileCooldown(' auth-one ')).toEqual({
      status: 'ok', auth_index: 'auth-one', models: ['model-a', 'model-b'],
    });
    expect(requests).toEqual([{
      method: 'POST', path: '/routing/cooldown/reset', body: { auth_index: 'auth-one' },
      query: undefined, timeoutMs: undefined,
    }]);
  });

  it('rejects a missing index before making a request', async () => {
    let called = false;
    const api = { post: async () => { called = true; return {}; } };
    await expect(resetAuthFileCooldown(' ', api)).rejects.toThrow();
    expect(called).toBe(false);
  });

  it('requires a successful acknowledgement for the selected credential', async () => {
    for (const response of [undefined, null, [], {},
      { status: 'error', auth_index: 'auth-one', error: 'operation failed' },
      { status: 'ok', auth_index: 'another-index' },
      { status: 'ok' },
      { status: 'ok', auth_index: 'auth-one', models: [null] },
      { status: 'ok', auth_index: 'auth-one', models: 'model-a' },
    ]) {
      await expect(resetAuthFileCooldown('auth-one', { post: async () => response })).rejects.toThrow();
    }
    for (const models of [[], null, undefined]) {
      expect(await resetAuthFileCooldown('auth-one', {
        post: async () => ({ status: 'ok', auth_index: 'auth-one', models }),
      })).toEqual({ status: 'ok', auth_index: 'auth-one', models: [] });
    }
  });

  it('preserves backend and transport failures without reporting successful reset', async () => {
    for (const message of [
      'Management API error (404): auth not found',
      'Management API error (404): 404 page not found',
      'Management API error (401): unauthorized',
      'Management API error (500): failed to reset quota',
      'Management API request failed: connection refused',
    ]) {
      const failure = new Error(message);
      mockIPC(() => { throw failure; });
      await expect(resetAuthFileCooldown('auth-one')).rejects.toBe(failure);
    }
  });
});

describe('cooldown snapshot and timer invariants', () => {
  const receivedAtMs = 10_000;
  const model = {
    scope: 'model', model_key: 'model-a', reason: 'quota',
    retry_at: '2040-01-01T00:00:32Z', remaining_seconds: 32,
  };

  it('counts each model once and does not infer timers from diagnostic backoff', () => {
    const snapshot = normalizeAuthFileCooldowns([
      model, { ...model, remaining_seconds: 10, backoff_level: 100 },
    ], receivedAtMs)!;
    const record = snapshot.records![1];
    expect(cooldownRemainingSeconds(record, receivedAtMs, receivedAtMs - 5000)).toBe(10);
    expect(cooldownRemainingSeconds(record, receivedAtMs, receivedAtMs + 1001)).toBe(9);
    expect(cooldownRemainingSeconds(record, receivedAtMs, receivedAtMs + 10_000)).toBe(0);
    expect(summarizeAuthFileCooldowns(snapshot, receivedAtMs)).toMatchObject({ modelCount: 1, earliestSeconds: 10 });
    const elapsed = summarizeAuthFileCooldowns(snapshot, receivedAtMs + 40_000);
    expect(elapsed.rows).toHaveLength(2);
    expect(elapsed).toMatchObject({ elapsed: true, modelCount: 0, earliestSeconds: 0 });
  });

  it('treats absent, unknown, fresh empty and expired snapshots as separate states', () => {
    expect(normalizeAuthFileCooldowns(undefined, receivedAtMs)).toBeUndefined();
    expect(normalizeAuthFileCooldowns(null, receivedAtMs)?.records).toBeNull();
    expect(normalizeAuthFileCooldowns([], receivedAtMs)?.records).toEqual([]);
    const expired = normalizeAuthFileCooldowns([model], receivedAtMs)!;
    expect(summarizeAuthFileCooldowns(expired, receivedAtMs + 33_000).elapsed).toBe(true);
    const refreshed = normalizeAuthFileCooldowns([], receivedAtMs + 33_000)!;
    expect(summarizeAuthFileCooldowns(refreshed, receivedAtMs + 33_000).elapsed).toBe(false);
    expect(refreshed.records).toEqual([]);
  });

  it('normalizes diagnostics without displaying arbitrary reason values or invalid dates', () => {
    for (const reason of [null, {}, 429, true, '']) {
      const snapshot = normalizeAuthFileCooldowns([{ ...model, reason }], receivedAtMs, 'invalid');
      expect(snapshot?.observedAt).toBeUndefined();
      expect(snapshot?.records?.[0].reason).toBe('unknown');
    }
    for (const reason of ['future_reason', '__proto__', 'constructor', '<script>']) {
      const record = normalizeAuthFileCooldowns([{ ...model, reason }], receivedAtMs)!.records![0];
      expect(cooldownReasonKey(record.reason)).toBe('authFiles.health.reason.unknown');
    }
    expect(normalizeAuthFileCooldowns([
      { ...model, remaining_seconds: Number.MAX_SAFE_INTEGER },
    ], receivedAtMs)?.records).toBeNull();
  });
});

const cooldownRecord = {
  scope: 'model', model_key: 'provider/model', reason: 'payment_required',
  retry_at: '2099-01-01T00:00:00Z', remaining_seconds: 600,
};
const coolingFile = (auth_index: string) => ({ auth_index, cooldowns: [cooldownRecord] });
const cooledFile = (auth_index: string) => ({ auth_index, cooldowns: [] });
const oauthFile = (auth_index: string, extra: Record<string, unknown> = {}) =>
  ({ auth_index, name: 'cred.json', account_type: 'oauth', source: 'file', ...extra });

function fakeCore(options: { clearsOnReset: boolean; clearsOnReload: boolean }) {
  const calls: string[] = [];
  let reloaded = false;
  const api: CooldownClearApi = {
    reset: async (authIndex) => { calls.push('reset:' + authIndex); },
    patchStatus: async (_file, disabled) => { calls.push('disabled:' + disabled); if (!disabled) reloaded = true; },
    refresh: async () => {
      calls.push('refresh');
      return [options.clearsOnReset || (reloaded && options.clearsOnReload) ? cooledFile('a1') : coolingFile('a1')];
    },
  };
  return { api, calls };
}

describe('credential cooldown clear', () => {
  let originalWindow: PropertyDescriptor | undefined;
  beforeEach(() => {
    originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
    Object.defineProperty(globalThis, 'window', { value: {}, writable: true, configurable: true });
  });
  afterEach(() => {
    if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
    else Reflect.deleteProperty(globalThis, 'window');
  });

  it('keeps the plain reset path when the core clears the cooldown', async () => {
    const core = fakeCore({ clearsOnReset: true, clearsOnReload: true });
    expect(await clearAuthFileCooldown(oauthFile('a1'), core.api)).toBe('cleared');
    expect(core.calls).toEqual(['reset:a1', 'refresh']);
  });

  it('reloads the credential when the core keeps a non-quota cooldown', async () => {
    const core = fakeCore({ clearsOnReset: false, clearsOnReload: true });
    expect(await clearAuthFileCooldown(oauthFile('a1'), core.api)).toBe('reload-cleared');
    expect(core.calls).toEqual(['reset:a1', 'refresh', 'disabled:true', 'disabled:false', 'refresh']);
  });

  it('reports a cooldown that neither step can clear', async () => {
    const core = fakeCore({ clearsOnReset: false, clearsOnReload: false });
    expect(await clearAuthFileCooldown(oauthFile('a1'), core.api)).toBe('stuck');
    expect(core.calls).toEqual(['reset:a1', 'refresh', 'disabled:true', 'disabled:false', 'refresh']);
  });

  it('never reloads runtime-only, api-key or already disabled credentials', async () => {
    for (const file of [
      { auth_index: 'a1', name: 'runtime.json', runtime_only: true, cooldowns: [cooldownRecord] },
      { auth_index: 'a1', name: 'key.json', account_type: 'api_key', cooldowns: [cooldownRecord] },
      oauthFile('a1', { disabled: true, cooldowns: [cooldownRecord] }),
    ]) {
      const core = fakeCore({ clearsOnReset: false, clearsOnReload: true });
      expect(await clearAuthFileCooldown(file, core.api)).toBe('stuck');
      expect(core.calls).toEqual(['reset:a1', 'refresh']);
    }
  });

  it('requires an auth index before calling the core', async () => {
    const core = fakeCore({ clearsOnReset: true, clearsOnReload: true });
    await expect(clearAuthFileCooldown({ name: 'cred.json' }, core.api)).rejects.toThrow();
    expect(core.calls).toEqual([]);
  });

  it('retries the re-enable once so a transient failure cannot strand the credential', async () => {
    const calls: string[] = [];
    let enableAttempts = 0;
    let refreshes = 0;
    const api: CooldownClearApi = {
      reset: async () => { calls.push('reset'); },
      patchStatus: async (_file, disabled) => {
        calls.push('disabled:' + disabled);
        if (!disabled) { enableAttempts += 1; if (enableAttempts === 1) throw new Error('temporary failure'); }
      },
      refresh: async () => { calls.push('refresh'); refreshes += 1; return [refreshes === 1 ? coolingFile('a1') : cooledFile('a1')]; },
    };
    expect(await clearAuthFileCooldown(oauthFile('a1'), api)).toBe('reload-cleared');
    expect(calls).toEqual(['reset', 'refresh', 'disabled:true', 'disabled:false', 'disabled:false', 'refresh']);
  });

  it('surfaces the failure when the credential cannot be re-enabled', async () => {
    const api: CooldownClearApi = {
      reset: async () => {},
      patchStatus: async (_file, disabled) => { if (!disabled) throw new Error('enable failed'); },
      refresh: async () => [coolingFile('a1')],
    };
    await expect(clearAuthFileCooldown(oauthFile('a1'), api)).rejects.toThrow('enable failed');
  });

  it('fails closed when refresh after reset returns no list or omits the credential', async () => {
    for (const files of [undefined, [], [coolingFile('a2')]] as const) {
      const calls: string[] = [];
      const api: CooldownClearApi = {
        reset: async () => { calls.push('reset'); },
        patchStatus: async (_file, disabled) => { calls.push('disabled:' + disabled); },
        refresh: async () => { calls.push('refresh'); return files; },
      };
      await expect(clearAuthFileCooldown(oauthFile('a1'), api)).rejects.toThrow();
      expect(calls).toEqual(['reset', 'refresh']);
    }
  });

  it('fails closed when refresh after reload cannot confirm the credential state', async () => {
    const calls: string[] = [];
    let refreshes = 0;
    const api: CooldownClearApi = {
      reset: async () => { calls.push('reset'); },
      patchStatus: async (_file, disabled) => { calls.push('disabled:' + disabled); },
      refresh: async () => {
        calls.push('refresh');
        refreshes += 1;
        return refreshes === 1 ? [coolingFile('a1')] : undefined;
      },
    };
    await expect(clearAuthFileCooldown(oauthFile('a1'), api)).rejects.toThrow();
    expect(calls).toEqual(['reset', 'refresh', 'disabled:true', 'disabled:false', 'refresh']);
  });

  it('distinguishes cooling, clear and unknown states on the refreshed snapshot', () => {
    expect(authFileStillCooling(undefined, 'a1')).toBeNull();
    expect(authFileStillCooling([], 'a1')).toBeNull();
    expect(authFileStillCooling([coolingFile('a2')], 'a1')).toBeNull();
    expect(authFileStillCooling([cooledFile('a2'), cooledFile('a1')], 'a1')).toBe(false);
    expect(authFileStillCooling([{ auth_index: 'a1' }], 'a1')).toBe(false);
    expect(authFileStillCooling([{ auth_index: 'a1', cooldowns: null }], 'a1')).toBe(false);
    expect(authFileStillCooling([coolingFile('a1')], 'a1')).toBe(true);
  });
});
