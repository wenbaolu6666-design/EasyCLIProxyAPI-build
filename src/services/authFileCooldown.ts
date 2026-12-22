import { getCurrentLocale, translate } from '../i18n';
import {
  authFileCooldownResetIndex, isOAuthCredentialFile, resetAuthFileCooldown,
  setOAuthCredentialFileDisabled, type AuthFileRecord,
} from './authFiles';
import { managementApi, responseList } from './managementApi';

/**
 * Outcome of an operator-initiated cooldown clear.
 *
 * - `cleared`: the core reset removed the cooldown.
 * - `reload-cleared`: the core reset cannot drop this cooldown (it keeps
 *   non-quota deadlines such as 401/402/403 on purpose), so the credential was
 *   reloaded — briefly disabled, then re-enabled — and the cooldown is gone.
 * - `stuck`: the cooldown survived both steps; the upstream error needs fixing.
 */
export type CooldownClearOutcome = 'cleared' | 'reload-cleared' | 'stuck';

export type CooldownClearApi = {
  reset: (authIndex: string) => Promise<unknown>;
  patchStatus: (file: AuthFileRecord, disabled: boolean) => Promise<void>;
  refresh: () => Promise<readonly AuthFileRecord[] | undefined>;
};

const defaultApi: CooldownClearApi = {
  reset: (authIndex) => resetAuthFileCooldown(authIndex),
  patchStatus: (file, disabled) => setOAuthCredentialFileDisabled(file, disabled),
  refresh: async () => responseList(await managementApi.get('/credentials'), 'files'),
};

/**
 * 内核仅返回尚未过期的本地冷却记录。若刷新失败、被并发请求取消或列表中找不到目标凭据，
 * 返回 `null`（状态未知），避免调用方把未知结果误判为“已清除”。
 */
export const authFileStillCooling = (
  files: readonly AuthFileRecord[] | undefined,
  authIndex: string,
): boolean | null => {
  if (!Array.isArray(files)) return null;
  const match = files.find((file) => authFileCooldownResetIndex(file) === authIndex);
  if (!match) return null;
  return Array.isArray(match.cooldowns) && match.cooldowns.length > 0;
};

const assertCoolingState = (
  files: readonly AuthFileRecord[] | undefined,
  authIndex: string,
): boolean => {
  const state = authFileStillCooling(files, authIndex);
  if (state === null) throw new Error(translate(getCurrentLocale(), 'authFiles.cooldown.invalidResponse'));
  return state;
};

/**
 * Reloading a credential rebuilds its runtime state. The status PATCH is
 * idempotent, so one retry keeps a transient failure from stranding the
 * credential in the disabled state.
 */
const reloadCredentialRuntime = async (file: AuthFileRecord, api: CooldownClearApi): Promise<void> => {
  await api.patchStatus(file, true);
  try {
    await api.patchStatus(file, false);
  } catch (firstFailure) {
    try {
      await api.patchStatus(file, false);
    } catch {
      throw firstFailure;
    }
  }
};

/**
 * Clears a credential's local routing cooldown and reports what actually
 * happened, so the caller never claims a success the core did not deliver.
 */
export const clearAuthFileCooldown = async (
  file: AuthFileRecord,
  api: CooldownClearApi = defaultApi,
): Promise<CooldownClearOutcome> => {
  const authIndex = authFileCooldownResetIndex(file);
  if (!authIndex) throw new Error(translate(getCurrentLocale(), 'authFiles.cooldown.missingIndex'));
  await api.reset(authIndex);
  if (!assertCoolingState(await api.refresh(), authIndex)) return 'cleared';
  // The core reset only strips quota-owned state while preserving independent
  // non-quota deadlines, and it cannot reload a runtime-only or disabled
  // credential, so those stay stuck.
  if (!isOAuthCredentialFile(file) || file.disabled === true) return 'stuck';
  await reloadCredentialRuntime(file, api);
  return assertCoolingState(await api.refresh(), authIndex) ? 'stuck' : 'reload-cleared';
};
