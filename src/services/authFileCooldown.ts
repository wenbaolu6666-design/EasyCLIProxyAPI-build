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
 * The core reports only unexpired local restrictions, so any record left on the
 * refreshed credential still blocks it. A disabled credential reports none.
 */
export const authFileStillCooling = (files: readonly AuthFileRecord[] | undefined, authIndex: string): boolean => {
  const match = files?.find((file) => authFileCooldownResetIndex(file) === authIndex);
  return Boolean(match && Array.isArray(match.cooldowns) && match.cooldowns.length > 0);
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
  if (!authFileStillCooling(await api.refresh(), authIndex)) return 'cleared';
  // The core reset only strips quota-owned state while preserving independent
  // non-quota deadlines, and it cannot reload a runtime-only or disabled
  // credential, so those stay stuck.
  if (!isOAuthCredentialFile(file) || file.disabled === true) return 'stuck';
  await reloadCredentialRuntime(file, api);
  return authFileStillCooling(await api.refresh(), authIndex) ? 'stuck' : 'reload-cleared';
};
