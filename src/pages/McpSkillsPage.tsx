import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  Blocks, Check, ChevronDown, Copy, Edit3, FolderOpen, Info, Plus, RotateCw, Search, Sparkles, Trash2, Upload, X,
} from 'lucide-react';
import { copyTextToClipboard } from '../services/clipboard';
import { Tabs } from '../components/Tabs';
import { SegmentedControl } from '../components/SegmentedControl';
import { Switch } from '../components/Switch';
import { Notice, type NoticeLevel } from '../components/Notice';
import { EmptyState } from '../components/EmptyState';
import { Dialog } from '../components/Dialog';
import { DropdownMenu } from '../components/DropdownMenu';
import { MarkdownView } from '../components/MarkdownView';
import { openExternalUrl } from '../services/appSettings';
import { useI18n } from '../i18n';
import { hasBackend, useRuntimeCapabilities } from '../services/platform';
import { mcpSkillsText, type McpSkillsMessageKey } from '../i18n/mcpSkills';
import {
  autoImportAgentTools, deleteMcpServer, errorMessage, exportMcpServersJson, getAgentToolSyncConflicts,
  getSkillDetail, importMcpServersJson, isBackendMissingError, isPreviewCommandMissing,
  listAgentToolClients, listMcpServers, listSkills, openMcpSkillsDirectory, resolveMcpSyncConflict,
  resolveSkillSyncConflict, saveMcpServer, setMcpServerClientEnabled, setMcpServerEnabled,
  setSkillClientEnabled, setSkillEnabled, type AgentToolClient, type AgentToolSyncConflict,
  type ImportResult, type McpServer, type McpTransport, type SkillEntry, type SkillSource,
} from '../services/mcpSkills';
import './McpSkillsPage.css';

type PageTab = 'mcp' | 'skills';
type ServerFilter = 'all' | 'enabled' | 'stdio' | 'http' | 'sse';
type SkillSourceFilter = 'all' | SkillSource;
type LoadError = { tone: 'warn' | 'error'; message: string };
type KvPair = { id: string; key: string; value: string };
type ServerDialogTarget = { mode: 'add' | 'edit'; server?: McpServer; duplicate?: boolean };
type ManageScope = 'center' | `agent:${string}`;
type ScopeItem = { value: ManageScope; label: ReactNode; title?: string };
type TranslateFn = (key: McpSkillsMessageKey, vars?: Record<string, string | number>) => string;
type NotifyFn = (tone: NoticeLevel, message: string) => void;
type ServerActions = {
  select: (id: string) => void; edit: (s: McpServer) => void; duplicate: (s: McpServer) => void;
  requestDelete: (id: string) => void; confirmDeleteStart: (id: string) => void;
  confirmDeleteCancel: () => void; deleteServer: (id: string) => void; toggle: (s: McpServer) => void;
};

const SERVER_FILTERS: readonly ServerFilter[] = ['all', 'enabled', 'stdio', 'http', 'sse'];
const SKILL_SOURCES: readonly SkillSourceFilter[] = ['all', 'openclaw', 'workshop', 'project', 'custom'];
const SKILL_SOURCE_KEYS: Record<SkillSource, McpSkillsMessageKey> = {
  openclaw: 'sourceOpenClaw', workshop: 'sourceWorkshop', project: 'sourceProject', custom: 'sourceCustom',
};
const TRANSPORT_OPTIONS: readonly [McpTransport, McpSkillsMessageKey][] = [
  ['stdio', 'transportStdio'], ['http', 'transportHttp'], ['sse', 'transportSse'],
];
const KV_SECTIONS = [['env', 'addEnv'], ['headers', 'addHeader']] as const;
const IMPORT_PLACEHOLDER = '{\n  "mcpServers": {\n    "example": {\n      "command": "npx",\n      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/path"]\n    }\n  }\n}';

const openUrl = (url: string) => void openExternalUrl({ url }).catch(() => undefined);
const isPlainObject = (v: unknown): v is Record<string, unknown> => Boolean(v) && typeof v === 'object' && !Array.isArray(v);
const cleanStr = (v: unknown) => (typeof v === 'string' ? v.trim() : '');
const toStringMap = (v: unknown): Record<string, string> =>
  isPlainObject(v) ? Object.fromEntries(Object.entries(v).map(([k, val]) => [k, String(val ?? '')])) : {};
const toKvPairs = (map: Record<string, string> | undefined, prefix: string): KvPair[] =>
  Object.entries(map ?? {}).map(([key, value], idx) => ({ id: `${prefix}-${idx}-${Date.now()}`, key, value }));
const fromKvPairs = (pairs: KvPair[]): Record<string, string> =>
  Object.fromEntries(pairs.flatMap(({ key, value }) => (key.trim() ? [[key.trim(), value]] : [])));
const matchesServerQuery = (s: McpServer, q: string) =>
  [s.name, s.command, s.url, s.description, ...Object.values(s.clientNames ?? {})].some((v) => (v ?? '').toLowerCase().includes(q));
const AGENT_SCOPE_PREFIX = 'agent:';
const agentScope = (clientId: string): ManageScope => `${AGENT_SCOPE_PREFIX}${clientId}`;
const getScopeClientId = (scope: ManageScope): string | null => scope === 'center' ? null : scope.slice(AGENT_SCOPE_PREFIX.length);
const effectiveEnabled = (enabled: boolean, clients: Record<string, boolean> | undefined, clientId: string | null) =>
  enabled && (clientId === null || Boolean(clients?.[clientId]));
const hasClientBinding = (clients: Record<string, boolean> | undefined, clientId: string) =>
  Boolean(clients && Object.prototype.hasOwnProperty.call(clients, clientId));

async function withPreviewFallback<T>(run: () => Promise<T>, fallback: () => T): Promise<T> {
  try { return await run(); } catch (err) { if (hasBackend() || !isPreviewCommandMissing(err)) throw err; return fallback(); }
}

const formatExportMcpServers = (servers: McpServer[]): string => JSON.stringify({
  mcpServers: Object.fromEntries(servers.map((s) => [s.name, {
    type: s.transport, enabled: s.enabled, ...(s.description ? { description: s.description } : {}),
    ...(s.command?.trim() ? { command: s.command.trim() } : {}),
    ...(s.args?.length ? { args: s.args } : {}),
    ...(s.env && Object.keys(s.env).length ? { env: s.env } : {}),
    ...(s.url?.trim() ? { url: s.url.trim() } : {}),
    ...(s.headers && Object.keys(s.headers).length ? { headers: s.headers } : {}),
    ...(s.clients && Object.keys(s.clients).length ? { clients: s.clients } : {}),
  }])),
}, null, 2);

function parseImportMcpServers(parsed: unknown, current: McpServer[], invalidLabel: string) {
  const entries: Array<[string, Record<string, unknown>]> = Array.isArray(parsed)
    ? parsed.filter(isPlainObject).map((item) => [String(item.name ?? ''), item])
    : isPlainObject(parsed)
    ? Object.entries(isPlainObject(parsed.mcpServers) ? parsed.mcpServers : parsed).filter((e): e is [string, Record<string, unknown>] => isPlainObject(e[1]))
    : [];
  let added = 0, updated = 0, skipped = 0;
  const errors: string[] = [];
  const nextServers = [...current];
  for (const [fallbackName, obj] of entries) {
    const name = String(obj.name ?? fallbackName).trim();
    const rawTransport = String(obj.type ?? obj.transport ?? (obj.url ? 'http' : 'stdio')).trim().toLowerCase();
    const transport: McpTransport = rawTransport === 'http' || rawTransport === 'sse' ? rawTransport : 'stdio';
    const command = cleanStr(obj.command) || null;
    const url = cleanStr(obj.url) || null;
    if (!name || (transport === 'stdio' ? !command : !url)) {
      skipped += 1; errors.push(`${name || 'unnamed'}: ${invalidLabel}`); continue;
    }
    const idx = nextServers.findIndex((s) => s.name.toLowerCase() === name.toLowerCase());
    const candidate: McpServer = {
      id: idx >= 0 ? nextServers[idx].id : `mcp-${name}-${Date.now()}`,
      name, transport, command: transport === 'stdio' ? command : null,
      args: Array.isArray(obj.args) ? obj.args.map(String) : [], env: toStringMap(obj.env),
      url: transport !== 'stdio' ? url : null, headers: toStringMap(obj.headers),
      enabled: typeof obj.enabled === 'boolean' ? obj.enabled : true, description: cleanStr(obj.description) || null,
      clients: isPlainObject(obj.clients) ? Object.fromEntries(Object.entries(obj.clients).filter((entry): entry is [string, boolean] => typeof entry[1] === 'boolean')) : {},
    };
    if (idx >= 0) { nextServers[idx] = candidate; updated += 1; } else { nextServers.push(candidate); added += 1; }
  }
  return { nextServers, result: { added, updated, skipped, errors } as ImportResult };
}

function useMcpT(): TranslateFn {
  const { locale } = useI18n();
  return useCallback((key, vars) => mcpSkillsText(key, locale, vars), [locale]);
}

function useTransientCopy(ms = 2000) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (timerRef.current) clearTimeout(timerRef.current); }, []);
  const copy = useCallback(async (text: string) => {
    await copyTextToClipboard(text);
    setCopied(true);
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => setCopied(false), ms);
  }, [ms]);
  return [copied, copy] as const;
}

const SkeletonItems = ({ count, className }: { count: number; className: string }) =>
  <>{Array.from({ length: count }, (_, i) => <div key={i} className={className} />)}</>;
const TransportBadge = ({ transport }: { transport: McpTransport }) =>
  <span className={`mcp-transport-badge transport-${transport}`}>{transport}</span>;
const StatusDot = ({ active, large }: { active: boolean; large?: boolean }) =>
  <span className={`mcp-status-dot${large ? ' mcp-status-dot--lg' : ''} ${active ? 'active' : 'inactive'}`} aria-hidden="true" />;
const StatusSwitch = ({ name, enabled, rowError, disabled, title, onToggle }: {
  name: string; enabled: boolean; rowError?: string; disabled?: boolean; title?: string; onToggle: () => void;
}) => {
  const t = useMcpT();
  return (
    <>
      {rowError && <span className="mcp-row-error" role="alert" title={rowError}>{rowError}</span>}
      <Switch checked={enabled} size="sm" aria-label={t('enabledStatus', { name })} disabled={disabled} title={title} onChange={onToggle} />
    </>
  );
};

const AgentBadges = memo(function AgentBadges({ clients, bindings, enabled, scopeClient }: {
  clients: AgentToolClient[]; bindings?: Record<string, boolean>; enabled: boolean; scopeClient: AgentToolClient | null;
}) {
  const t = useMcpT();
  const visible = clients.filter((client) => hasClientBinding(bindings, client.id) || scopeClient?.id === client.id);
  if (visible.length === 0) {
    return <span className="mcp-agent-badges"><span className="mcp-agent-badge mcp-agent-badge--center">{t('centerOnly')}</span></span>;
  }
  return (
    <span className="mcp-agent-badges" aria-label={t('targetAgents')}>
      {visible.map((client) => {
        const active = Boolean(enabled && bindings?.[client.id]);
        return (
          <span key={client.id} className={`mcp-agent-badge${active ? ' active' : ''}`} data-agent-id={client.id}>
            <span className="mcp-agent-badge-dot" aria-hidden="true" />
            {client.name}
          </span>
        );
      })}
    </span>
  );
});

const SearchBox = memo(function SearchBox({ value, onChange, placeholderKey }: {
  value: string; onChange: (v: string) => void; placeholderKey: McpSkillsMessageKey;
}) {
  const t = useMcpT();
  const placeholder = t(placeholderKey);
  return (
    <div className="mcp-search-box">
      <Search size={15} aria-hidden="true" />
      <input type="search" placeholder={placeholder} value={value} onChange={(e) => onChange(e.target.value)} aria-label={placeholder} />
      {value && <button type="button" className="icon-button quiet" onClick={() => onChange('')} aria-label={t('clearSearch')}><X size={14} aria-hidden="true" /></button>}
    </div>
  );
});

function FilterChips<T extends string>({ ariaLabel, value, onChange, options }: {
  ariaLabel: string; value: T; onChange: (v: T) => void; options: readonly [T, string, number][];
}) {
  const items = useMemo(
    () => options.map(([val, label, count]) => ({ value: val, label: <><span>{label}</span><span className="mcp-chip-count">{count}</span></> })),
    [options],
  );
  return <SegmentedControl className="mcp-filter-chips" aria-label={ariaLabel} value={value} onChange={onChange} buttonClassName="mcp-filter-chip" selectedClassName="active" items={items} />;
}

const InlineErrorStrip = memo(function InlineErrorStrip({ error, spaced, onRetry }: {
  error: LoadError; spaced?: boolean; onRetry: () => void;
}) {
  const t = useMcpT();
  return (
    <div className={`mcp-inline-error-strip${spaced ? ' mcp-inline-error-strip--spaced' : ''}${error.tone === 'warn' ? ' mcp-inline-error-strip--warn' : ''}`} role="alert">
      <div className="mcp-inline-error-body">
        <Info size={14} className="mcp-inline-error-icon" aria-hidden="true" />
        <span className="mcp-inline-error-msg">{error.message}</span>
      </div>
      <button type="button" className="secondary-button compact-button" onClick={onRetry}>
        <RotateCw size={12} aria-hidden="true" /><span>{t('retry')}</span>
      </button>
    </div>
  );
});

const CopyActionButton = memo(function CopyActionButton({ className, text, labelKey, copiedKey, preventDefault }: {
  className: string; text: string; labelKey: McpSkillsMessageKey; copiedKey: McpSkillsMessageKey; preventDefault?: boolean;
}) {
  const t = useMcpT();
  const [copied, copy] = useTransientCopy(2000);
  return (
    <button type="button" className={className} onClick={(e) => { if (preventDefault) e.preventDefault(); void copy(text).catch(() => undefined); }}>
      {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
      <span>{t(copied ? copiedKey : labelKey)}</span>
    </button>
  );
});

function KvTable({ entries, keyCol }: { entries?: Record<string, string>; keyCol: 'keyColumn' | 'headerColumn' }) {
  const t = useMcpT();
  const rows = entries ? Object.entries(entries) : [];
  if (!rows.length) return <span>{t('none')}</span>;
  return (
    <table className="mcp-kv-table">
      <thead><tr><th>{t(keyCol)}</th><th>{t('valueColumn')}</th></tr></thead>
      <tbody>{rows.map(([k, v]) => <tr key={k}><td>{k}</td><td>{v}</td></tr>)}</tbody>
    </table>
  );
}

const KvEditor = memo(function KvEditor({ field, addKey, pairs, onUpdate }: {
  field: 'env' | 'headers'; addKey: 'addEnv' | 'addHeader'; pairs: KvPair[];
  onUpdate: (field: 'env' | 'headers', updater: (prev: KvPair[]) => KvPair[]) => void;
}) {
  const t = useMcpT();
  return (
    <div className="mcp-form-field">
      <div className="mcp-form-field-label">
        <span>{t(field)}</span>
        <button type="button" className="secondary-button compact-button"
          onClick={() => onUpdate(field, (p) => [...p, { id: `${field}-${Date.now()}-${p.length}`, key: '', value: '' }])}>
          <Plus size={13} aria-hidden="true" /><span>{t(addKey)}</span>
        </button>
      </div>
      <div className="mcp-kv-editor">
        {pairs.map((pair, idx) => (
          <div key={pair.id} className="mcp-kv-row">
            {(['key', 'value'] as const).map((prop) => (
              <input key={prop} type="text" className="config-dialog-text-input"
                placeholder={t(prop === 'key' ? 'keyPlaceholder' : 'valuePlaceholder')} value={pair[prop]}
                onChange={(e) => { const val = e.target.value; onUpdate(field, (p) => p.map((it, i) => (i === idx ? { ...it, [prop]: val } : it))); }} />
            ))}
            <button type="button" className="icon-button quiet" onClick={() => onUpdate(field, (p) => p.filter((_, i) => i !== idx))} aria-label={t('remove')}>
              <X size={15} aria-hidden="true" />
            </button>
          </div>
        ))}
      </div>
    </div>
  );
});

const FormField = ({ id, label, error, hint, children }: {
  id: string; label: string; error?: string | null; hint?: string; children: ReactNode;
}) => (
  <div className="mcp-form-field">
    <label htmlFor={id}>
      <span>{label}</span>
      {error && <span className="mcp-field-error">{error}</span>}
      {hint && <span className="mcp-field-hint">{hint}</span>}
    </label>
    {children}
  </div>
);

function McpDialogShell({
  titleId, title, onClose, cancelKey = 'cancel', cancelDisabled, submitKey, submitDisabled, onSubmit, children,
}: {
  titleId: string; title: string; onClose: () => void; cancelKey?: McpSkillsMessageKey; cancelDisabled?: boolean;
  submitKey?: McpSkillsMessageKey; submitDisabled?: boolean; onSubmit?: () => void; children: ReactNode;
}) {
  const t = useMcpT();
  return (
    <Dialog className="config-dialog mcp-form-dialog" labelledBy={titleId} onClose={onClose} closeDisabled={cancelDisabled} dismissOnBackdrop>
      <div className="mcp-dialog-header">
        <h2 id={titleId}>{title}</h2>
        <button type="button" className="icon-button quiet" onClick={onClose} disabled={cancelDisabled} aria-label={t('close')}><X size={18} aria-hidden="true" /></button>
      </div>
      <div className="mcp-dialog-scroll-body">{children}</div>
      <div className="config-dialog-actions two-actions">
        <button type="button" className="secondary-button" onClick={onClose} disabled={cancelDisabled}>{t(cancelKey)}</button>
        {submitKey && onSubmit && <button type="button" className="primary-button" disabled={submitDisabled} onClick={onSubmit}>{t(submitKey)}</button>}
      </div>
    </Dialog>
  );
}

function ListSection({ loading, skeleton, error, spacedError, onRetry, total, filtered, empty, noMatch, children }: {
  loading: boolean; skeleton: { wrap: string; item: string; count: number };
  error: LoadError | null; spacedError?: boolean; onRetry: () => void; total: number; filtered: number;
  empty: { icon: ReactNode; title: McpSkillsMessageKey; hint: McpSkillsMessageKey; action?: ReactNode };
  noMatch: { title: McpSkillsMessageKey; hint: McpSkillsMessageKey; onReset: () => void };
  children: ReactNode;
}) {
  const t = useMcpT();
  if (loading) return <div className={skeleton.wrap} aria-busy="true"><span className="sr-only">{t('loading')}</span><SkeletonItems count={skeleton.count} className={skeleton.item} /></div>;
  return (
    <>
      {error && <InlineErrorStrip error={error} spaced={spacedError} onRetry={onRetry} />}
      {total === 0 ? (
        <EmptyState variant="compact" icon={empty.icon} title={t(empty.title)} action={empty.action}>{t(empty.hint)}</EmptyState>
      ) : filtered === 0 ? (
        <EmptyState variant="compact" title={t(noMatch.title)}
          action={<button type="button" className="secondary-button" onClick={noMatch.onReset}>{t('resetFilters')}</button>}>
          {t(noMatch.hint)}
        </EmptyState>
      ) : children}
    </>
  );
}

const ServerRow = memo(function ServerRow({ server, selected, rowError, actions, clients, scopeClient, conflicts, onClientToggle }: {
  server: McpServer; selected: boolean; rowError?: string; actions: ServerActions; clients: AgentToolClient[];
  scopeClient: AgentToolClient | null; conflicts: AgentToolSyncConflict[];
  onClientToggle: (server: McpServer, client: string, enabled: boolean) => void;
}) {
  const t = useMcpT();
  const cmdOrUrl = server.transport === 'stdio' ? [server.command, ...(server.args ?? [])].filter(Boolean).join(' ') : server.url ?? '';
  const scopeEnabled = effectiveEnabled(server.enabled, server.clients, scopeClient?.id ?? null);
  const scopeConflict = scopeClient ? conflicts.some((item) => item.kind === 'mcp' && item.id === server.id && item.client === scopeClient.id) : false;
  const toggleScope = () => scopeClient ? onClientToggle(server, scopeClient.id, !scopeEnabled) : actions.toggle(server);
  const rowButtons = [
    ['edit', Edit3, t('editServer', { name: server.name }), false, () => actions.edit(server)],
    ['dup', Copy, t('duplicateServer', { name: server.name }), false, () => actions.duplicate(server)],
    ['del', Trash2, t('deleteServer', { name: server.name }), true, () => actions.requestDelete(server.id)],
  ] as const;
  return (
    <div role="listitem" className={`mcp-server-row-button ${selected ? 'active' : ''}`}>
      <button type="button" className="mcp-server-row-select" aria-pressed={selected} onClick={() => actions.select(server.id)}>
        <StatusDot active={scopeEnabled} />
        <span className="mcp-server-row-info">
          <span className="mcp-server-row-heading"><span className="mcp-server-name">{server.name}</span><TransportBadge transport={server.transport} /></span>
          <span className="mcp-server-row-desc-line" title={cmdOrUrl}>{cmdOrUrl || t('none')}</span>
          <AgentBadges clients={clients} bindings={server.clients} enabled={server.enabled} scopeClient={scopeClient} />
        </span>
      </button>
      <div className="mcp-server-row-right">
        <div className="mcp-server-row-actions">
          {rowButtons.map(([key, Icon, label, danger, run]) => (
            <button key={key} type="button" className={danger ? 'mcp-row-action-btn mcp-row-action-btn--danger' : 'mcp-row-action-btn'}
              aria-label={label} onClick={(e) => { e.stopPropagation(); run(); }}>
              <Icon size={13} aria-hidden="true" />
            </button>
          ))}
        </div>
        <StatusSwitch name={scopeClient ? `${scopeClient.name} · ${server.name}` : server.name} enabled={scopeEnabled} rowError={rowError}
          disabled={scopeConflict} title={scopeConflict ? t('resolveConflictFirst') : undefined} onToggle={toggleScope} />
      </div>
    </div>
  );
});

const ServerDetailPanel = memo(function ServerDetailPanel({ server, clients, conflicts, confirmingDelete, actions, onClientToggle, onResolveConflict }: {
  server: McpServer; clients: AgentToolClient[]; conflicts: AgentToolSyncConflict[]; confirmingDelete: boolean; actions: ServerActions;
  onClientToggle: (server: McpServer, client: string, enabled: boolean) => void;
  onResolveConflict: (conflict: AgentToolSyncConflict, source: 'center' | 'agent') => void;
}) {
  const t = useMcpT();
  const rawJson = useMemo(() => JSON.stringify(server, null, 2), [server]);
  const detailButtons = [
    ['edit', Edit3, t('edit'), false, () => actions.edit(server)],
    ['dup', Copy, t('duplicate'), false, () => actions.duplicate(server)],
    ['del', Trash2, t('delete'), true, () => actions.confirmDeleteStart(server.id)],
  ] as const;
  const rows: [McpSkillsMessageKey, ReactNode][] = [
    ['transport', <TransportBadge transport={server.transport} />],
    ...(server.transport === 'stdio' ? [
      ['command', <code className="mcp-code-text">{server.command || '—'}</code>] as [McpSkillsMessageKey, ReactNode],
      ['args', server.args?.length ? <code className="mcp-code-text">{server.args.join(' ')}</code> : <span>{t('none')}</span>] as [McpSkillsMessageKey, ReactNode],
    ] : [['url', <code className="mcp-code-text">{server.url || '—'}</code>] as [McpSkillsMessageKey, ReactNode]]),
    ['env', <KvTable entries={server.env} keyCol="keyColumn" />],
    ['headers', <KvTable entries={server.headers} keyCol="headerColumn" />],
  ];
  return (
    <article className="mcp-detail-panel surface-panel">
      <header className="mcp-detail-header">
        <div className="mcp-detail-title-group">
          <div className="mcp-detail-title-row"><h2>{server.name}</h2><TransportBadge transport={server.transport} /><StatusDot active={server.enabled} large /></div>
        </div>
        {confirmingDelete ? (
          <div className="mcp-delete-confirm-box">
            <div className="mcp-delete-confirm-text">
              <span className="mcp-delete-confirm-title">{t('deleteConfirmTitle', { name: server.name })}</span>
              <span className="mcp-delete-confirm-desc">{t('deleteConfirmDesc')}</span>
              {Object.keys(server.clients ?? {}).length > 0 && (
                <span className="mcp-delete-confirm-desc">{t('deleteFromAgents', {
                  agents: Object.keys(server.clients).map(id => clients.find(c => c.id === id)?.name ?? id).join(', '),
                })}</span>
              )}
            </div>
            <div className="mcp-delete-confirm-actions">
              <button type="button" className="secondary-button" onClick={actions.confirmDeleteCancel}>{t('cancel')}</button>
              <button type="button" className="danger-button" onClick={() => actions.deleteServer(server.id)}>{t('confirmDelete')}</button>
            </div>
          </div>
        ) : (
          <div className="mcp-detail-actions">
            {detailButtons.map(([key, Icon, label, danger, run]) => (
              <button key={key} type="button" className={danger ? 'secondary-button text-danger' : 'secondary-button'} onClick={run}>
                <Icon size={14} aria-hidden="true" /><span>{label}</span>
              </button>
            ))}
          </div>
        )}
      </header>
      <p className={`mcp-server-desc-text ${server.description ? '' : 'muted'}`}>{server.description || t('noDescription')}</p>
      <dl className="mcp-detail-grid">
        {rows.map(([key, node]) => <Fragment key={key}><dt className="mcp-grid-dt">{t(key)}</dt><dd className="mcp-grid-dd">{node}</dd></Fragment>)}
      </dl>
      <div className="mcp-agent-targets">
        <div className="mcp-form-field-label"><span>{t('targetAgents')}</span></div>
        {!server.enabled && <span className="mcp-field-hint">{t('masterOff')}</span>}
        {clients.filter((client) => client.mcpSupported).map((client) => {
          const conflict = conflicts.find((item) => item.kind === 'mcp' && item.id === server.id && item.client === client.id);
          return (
            <div key={client.id} className="mcp-agent-toggle-wrap">
              <div className="mcp-agent-toggle">
                <span>{client.name}{server.clientNames?.[client.id] && <small className="mcp-agent-alias">{t('localAlias', { name: server.clientNames[client.id] })}</small>}</span>
                <Switch size="sm" aria-label={client.name} disabled={!server.enabled || Boolean(conflict)} checked={Boolean(server.clients?.[client.id])}
                  onChange={(event) => onClientToggle(server, client.id, event.target.checked)} />
              </div>
              {conflict && (
                <div className="mcp-conflict-strip" role="alert">
                  <span className="mcp-conflict-text">{conflict.message}<small>{conflict.agentSummary} · {conflict.centerSummary}</small></span>
                  <div className="mcp-conflict-actions">
                    <button type="button" className="secondary-button compact-button" onClick={() => onResolveConflict(conflict, 'agent')}>{t('conflictUseAgent')}</button>
                    <button type="button" className="secondary-button compact-button" onClick={() => onResolveConflict(conflict, 'center')}>{t('conflictKeepCenter')}</button>
                  </div>
                </div>
              )}
            </div>
          );
        })}
        {clients.filter((client) => client.mcpSupported).length === 0 && <span className="mcp-field-hint">{t('noDetectedAgents')}</span>}
      </div>
      <details className="mcp-raw-json-details">
        <summary>
          <span>{t('rawJson')}</span>
          <CopyActionButton className="mcp-copy-json-btn" text={rawJson} labelKey="copyJson" copiedKey="copied" preventDefault />
        </summary>
        <pre><code>{rawJson}</code></pre>
      </details>
    </article>
  );
});

const SkillCard = memo(function SkillCard({ skill, selected, rowError, clients, scopeClient, conflicts, onSelect, onToggle, onClientToggle }: {
  skill: SkillEntry; selected: boolean; rowError?: string; clients: AgentToolClient[]; scopeClient: AgentToolClient | null;
  conflicts: AgentToolSyncConflict[]; onSelect: (id: string) => void; onToggle: (s: SkillEntry) => void;
  onClientToggle: (skill: SkillEntry, client: string, enabled: boolean) => void;
}) {
  const t = useMcpT();
  const scopeEnabled = effectiveEnabled(skill.enabled, skill.clients, scopeClient?.id ?? null);
  const scopeConflict = scopeClient ? conflicts.some((item) => item.kind === 'skill' && item.id === skill.path && item.client === scopeClient.id) : false;
  const toggleScope = () => scopeClient ? onClientToggle(skill, scopeClient.id, !scopeEnabled) : onToggle(skill);
  return (
    <div role="listitem" className={`skill-card ${selected ? 'active' : ''}`}>
      <button type="button" className="skill-card-select" aria-pressed={selected} onClick={() => onSelect(skill.path)}>
        <span className="skill-card-heading">
          <span className="skill-card-name" title={skill.name}>{skill.name}</span>
          <span className={`skill-source-badge source-${skill.source}`}>{t(SKILL_SOURCE_KEYS[skill.source])}</span>
        </span>
        <span className="skill-card-description" title={skill.description}>{skill.description || t('noDescription')}</span>
        <AgentBadges clients={clients} bindings={skill.clients} enabled={skill.enabled} scopeClient={scopeClient} />
        <span className="skill-card-meta-line muted">
          <span className="skill-card-file-count">{t('filesCount', { count: skill.fileCount })}</span>
          <span className="skill-card-meta-dot">·</span>
          <span className="skill-card-path" title={skill.path}>{skill.path}</span>
        </span>
      </button>
      <div className="skill-card-switch-wrap">
        <StatusSwitch name={scopeClient ? `${scopeClient.name} · ${skill.name}` : skill.name} enabled={scopeEnabled} rowError={rowError}
          disabled={Boolean(scopeConflict)} title={scopeConflict ? t('resolveConflictFirst') : undefined} onToggle={toggleScope} />
      </div>
    </div>
  );
});

const SkillDetailPanel = memo(function SkillDetailPanel({ skill, clients, conflicts, rowError, onClose, onToggle, onClientToggle, onResolveConflict }: {
  skill: SkillEntry; clients: AgentToolClient[]; conflicts: AgentToolSyncConflict[]; rowError?: string; onClose: () => void; onToggle: (s: SkillEntry) => void;
  onClientToggle: (skill: SkillEntry, client: string, enabled: boolean) => void;
  onResolveConflict: (conflict: AgentToolSyncConflict, source: 'center' | 'agent') => void;
}) {
  const t = useMcpT();
  const [state, setState] = useState<{ loading: boolean; detail: string | null; error: string | null }>({ loading: true, detail: null, error: null });
  const reqIdRef = useRef(0);

  const fetchDetail = useCallback(async (path: string) => {
    const reqId = ++reqIdRef.current;
    setState({ loading: true, detail: null, error: null });
    try {
      const detail = await getSkillDetail(path);
      if (reqId === reqIdRef.current) setState({ loading: false, detail, error: null });
    } catch (err) {
      if (reqId === reqIdRef.current) setState({ loading: false, detail: null, error: errorMessage(err) });
    }
  }, []);

  useEffect(() => { void fetchDetail(skill.path); }, [skill.path, fetchDetail]);
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => { if (e.key === 'Escape') onClose(); };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  return (
    <div className="skill-detail-desktop-wrapper" onClick={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <aside className="skill-detail-panel">
        <header className="skill-detail-sticky-header">
          <div className="skill-detail-header-row1">
            <div className="skill-detail-name-wrap">
              <h2 title={skill.name}>{skill.name}</h2>
              <span className={`skill-source-badge source-${skill.source}`}>{t(SKILL_SOURCE_KEYS[skill.source])}</span>
            </div>
            <div className="skill-detail-header-controls">
              <StatusSwitch name={skill.name} enabled={skill.enabled} rowError={rowError} onToggle={() => onToggle(skill)} />
              <button type="button" className="icon-button quiet" onClick={onClose} aria-label={t('close')}><X size={16} aria-hidden="true" /></button>
            </div>
          </div>
          <div className="skill-detail-header-row2">
            <span className="skill-detail-path-text" title={skill.path}>{skill.path}</span>
            <CopyActionButton className="skill-copy-path-btn" text={skill.path} labelKey="copyPath" copiedKey="copiedPath" />
          </div>
          <div className="mcp-agent-targets mcp-agent-targets--inline">
            {!skill.enabled && <span className="mcp-field-hint">{t('masterOff')}</span>}
            {clients.filter((client) => client.skillSupported).map((client) => {
              const conflict = conflicts.find((item) => item.kind === 'skill' && item.id === skill.path && item.client === client.id);
              return (
                <div key={client.id} className="mcp-agent-toggle-wrap">
                  <div className="mcp-agent-toggle">
                    <span>{client.name}</span>
                    <Switch size="sm" aria-label={client.name} disabled={!skill.enabled || Boolean(conflict)} checked={Boolean(skill.clients?.[client.id])}
                      onChange={(event) => onClientToggle(skill, client.id, event.target.checked)} />
                  </div>
                  {conflict && (
                    <div className="mcp-conflict-strip" role="alert">
                      <span className="mcp-conflict-text">{conflict.message}<small>{conflict.agentSummary} · {conflict.centerSummary}</small></span>
                      <div className="mcp-conflict-actions">
                        <button type="button" className="secondary-button compact-button" onClick={() => onResolveConflict(conflict, 'agent')}>{t('conflictUseAgent')}</button>
                        <button type="button" className="secondary-button compact-button" onClick={() => onResolveConflict(conflict, 'center')}>{t('conflictKeepCenter')}</button>
                      </div>
                    </div>
                  )}
                </div>
              );
            })}
            {clients.filter((client) => client.skillSupported).length === 0 && <span className="mcp-field-hint">{t('noDetectedAgents')}</span>}
          </div>
        </header>
        <div className="skill-prose-scroll">
          {state.loading ? (
            <div aria-busy="true">
              <span className="sr-only">{t('loading')}</span><p>{t('loadingSkill')}</p>
              <div className="mcp-skeleton-lines"><SkeletonItems count={4} className="mcp-skeleton-bar" /></div>
            </div>
          ) : state.error ? (
            <Notice tone="error">
              <p>{state.error}</p>
              <button type="button" className="secondary-button compact-button mcp-retry-button" onClick={() => void fetchDetail(skill.path)}>
                <RotateCw size={12} aria-hidden="true" /><span>{t('retry')}</span>
              </button>
            </Notice>
          ) : state.detail?.trim() ? (
            <MarkdownView className="mcp-markdown-prose" content={state.detail} onOpenUrl={openUrl} />
          ) : <EmptyState variant="compact" title={t('skillDetailEmpty')} />}
        </div>
      </aside>
    </div>
  );
});

const ServerFormDialog = memo(function ServerFormDialog({ target, servers, clients, onClose, onSaved, onNotify }: {
  target: ServerDialogTarget; servers: McpServer[]; clients: AgentToolClient[]; onClose: () => void; onSaved: (s: McpServer) => void; onNotify: NotifyFn;
}) {
  const t = useMcpT();
  const src = target.server;
  const [selected, setSelected] = useState<Record<string, boolean>>(() =>
    target.mode === 'edit' ? { ...src?.clients } : {});
  const [saveError, setSaveError] = useState<string | null>(null);
  const [form, setForm] = useState(() => ({
    id: target.mode === 'edit' && src ? src.id : `server-${Date.now()}`,
    name: src ? (target.duplicate ? `${src.name} (copy)` : src.name) : '',
    transport: (src?.transport ?? 'stdio') as McpTransport,
    command: src?.command ?? '', args: (src?.args ?? []).join('\n'), url: src?.url ?? '',
    env: toKvPairs(src?.env, 'env'), headers: toKvPairs(src?.headers, 'header'),
    enabled: src?.enabled ?? true, description: src?.description ?? '',
  }));
  const [touched, setTouched] = useState<Record<string, boolean>>({});
  const [submitAttempted, setSubmitAttempted] = useState(false);
  const [saving, setSaving] = useState(false);

  const patch = <K extends keyof typeof form>(key: K, val: (typeof form)[K]) => setForm((p) => ({ ...p, [key]: val }));
  const updateKv = useCallback(
    (field: 'env' | 'headers', updater: (prev: KvPair[]) => KvPair[]) => setForm((p) => ({ ...p, [field]: updater(p[field]) })),
    [],
  );

  const validation = useMemo(() => {
    const trimmedName = form.name.trim();
    const nameError = !trimmedName ? t('nameRequired')
      : servers.some((s) => s.id !== form.id && s.name.trim().toLowerCase() === trimmedName.toLowerCase()) ? t('nameDuplicate') : null;
    const commandError = form.transport === 'stdio' && !form.command.trim() ? t('commandRequired') : null;
    const trimmedUrl = form.url.trim();
    const urlError = form.transport !== 'stdio'
      ? !trimmedUrl ? t('urlRequired') : !/^https?:\/\/.+/i.test(trimmedUrl) ? t('urlInvalid') : null : null;
    return { isValid: !nameError && !commandError && !urlError, nameError, commandError, urlError };
  }, [form.name, form.transport, form.command, form.url, form.id, servers, t]);

  const transportItems = useMemo(() => TRANSPORT_OPTIONS.map(([value, key]) => ({ value, label: t(key) })), [t]);
  const textField = (
    key: 'name' | 'command' | 'url', id: string, labelKey: McpSkillsMessageKey,
    placeholderKey: McpSkillsMessageKey, error: string | null, type: 'text' | 'url' = 'text',
  ) => (
    <FormField id={id} label={t(labelKey)} error={submitAttempted || touched[key] ? error : null}>
      <input id={id} type={type} className="config-dialog-text-input" placeholder={t(placeholderKey)} value={form[key]}
        onChange={(e) => patch(key, e.target.value)} onBlur={() => setTouched((p) => (p[key] ? p : { ...p, [key]: true }))} />
    </FormField>
  );

  const handleSubmit = async () => {
    setSubmitAttempted(true);
    if (!validation.isValid) return;
    setSaving(true);
    const serverToSave: McpServer = {
      id: form.id || `server-${Date.now()}`, name: form.name.trim(), transport: form.transport,
      command: form.transport === 'stdio' ? form.command.trim() : null,
      args: form.transport === 'stdio' ? (src && form.args === src.args.join('\n') ? src.args : form.args.split('\n').filter(Boolean)) : [],
      env: fromKvPairs(form.env), url: form.transport !== 'stdio' ? form.url.trim() : null,
      headers: fromKvPairs(form.headers), enabled: form.enabled, description: form.description.trim() || null,
      clients: selected,
    };
    try {
      const saved = await withPreviewFallback(() => saveMcpServer(serverToSave), () => serverToSave);
      onSaved(saved);
    } catch (err) {
      setSaveError(errorMessage(err));
      onNotify('error', errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <McpDialogShell titleId="mcp-server-form-title" title={t(target.mode === 'add' ? 'addTitle' : 'editTitle')}
      onClose={onClose} cancelDisabled={saving} submitKey={saving ? 'saving' : 'save'}
      submitDisabled={!validation.isValid || saving} onSubmit={() => void handleSubmit()}>
      {textField('name', 'mcp-field-name', 'serverName', 'serverNamePlaceholder', validation.nameError)}
      <div className="mcp-form-field">
        <div className="mcp-form-field-label" id="mcp-transport-label"><span>{t('transport')}</span></div>
        <SegmentedControl className="mcp-transport-selector" aria-labelledby="mcp-transport-label" value={form.transport}
          onChange={(v) => patch('transport', v)} buttonClassName="mcp-transport-option" selectedClassName="selected" items={transportItems} />
      </div>
      {form.transport === 'stdio' ? (
        <>
          {textField('command', 'mcp-field-command', 'command', 'commandPlaceholder', validation.commandError)}
          <FormField id="mcp-field-args" label={t('argsLabel')} hint={t('argsHint')}>
            <textarea id="mcp-field-args" className="config-dialog-text-input mcp-code-input" rows={4}
              placeholder={t('argsPlaceholder')} value={form.args} onChange={(e) => patch('args', e.target.value)} />
          </FormField>
        </>
      ) : textField('url', 'mcp-field-url', 'url', 'urlPlaceholder', validation.urlError, 'url')}
      {KV_SECTIONS.map(([field, addKey]) => <KvEditor key={field} field={field} addKey={addKey} pairs={form[field]} onUpdate={updateKv} />)}
      <FormField id="mcp-field-description" label={t('serverDescription')}>
        <textarea id="mcp-field-description" className="config-dialog-text-input" rows={2}
          placeholder={t('descriptionPlaceholder')} value={form.description} onChange={(e) => patch('description', e.target.value)} />
      </FormField>
      <div className="mcp-agent-targets">
        <div className="mcp-form-field-label">{t('targetAgents')}</div>
        <span className="mcp-field-hint">{t('targetHint')}</span>
        <div className="mcp-agent-targets--form">
          {clients.filter(c => c.mcpSupported).map(c => (
            <div className="mcp-agent-toggle" key={c.id}>
              <span>{c.name}</span>
              <Switch size="sm" aria-label={c.name} checked={Boolean(selected[c.id])} disabled={saving}
                onChange={event => {
                  const checked = event.target.checked;
                  setSelected(prev => {
                    const next = { ...prev };
                    if (checked || (target.mode === 'edit' && Object.prototype.hasOwnProperty.call(src?.clients ?? {}, c.id))) next[c.id] = checked;
                    else delete next[c.id];
                    return next;
                  });
                }} />
            </div>
          ))}
        </div>
        {!clients.some(c => c.mcpSupported) && <span className="mcp-field-hint">{t('noDetectedAgents')}</span>}
      </div>
      {saveError && <Notice tone="error">{saveError}</Notice>}
      <div className="mcp-form-field mcp-form-field--tight">
        <Switch checked={form.enabled} label={t('enableOnSave')} onChange={(e) => patch('enabled', e.target.checked)} />
      </div>
    </McpDialogShell>
  );
});

const ImportServersDialog = memo(function ImportServersDialog({ servers, onClose, onReload, onLocalImport, onNotify }: {
  servers: McpServer[]; onClose: () => void; onReload: () => void;
  onLocalImport: (nextServers: McpServer[]) => void; onNotify: NotifyFn;
}) {
  const t = useMcpT();
  const [raw, setRaw] = useState('');
  const [importing, setImporting] = useState(false);
  const [result, setResult] = useState<ImportResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async () => {
    if (!raw.trim()) return;
    let parsed: unknown;
    try { parsed = JSON.parse(raw); } catch { setError(t('invalidJson')); return; }
    if (!parsed || typeof parsed !== 'object') { setError(t('invalidJson')); return; }
    setImporting(true);
    setError(null);
    try {
      const importRes = await withPreviewFallback(
        async () => { const res = await importMcpServersJson(raw.trim()); onReload(); return res; },
        () => { const local = parseImportMcpServers(parsed, servers, t('invalidServerConfig')); onLocalImport(local.nextServers); return local.result; },
      );
      setResult(importRes);
      onNotify('success', t('importSummary', { added: importRes.added, updated: importRes.updated, skipped: importRes.skipped }));
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setImporting(false);
    }
  };

  return (
    <McpDialogShell titleId="mcp-import-title" title={t('importTitle')} onClose={onClose}
      cancelKey={result ? 'close' : 'cancel'} cancelDisabled={importing} submitKey={result ? undefined : importing ? 'saving' : 'importAction'}
      submitDisabled={!raw.trim() || importing} onSubmit={() => void handleSubmit()}>
      <p className="mcp-field-hint">{t('importHint')}</p>
      {error && <Notice tone="error">{error}</Notice>}
      {result ? (
        <div className="mcp-import-summary-card">
          <strong>{t('importResult')}</strong>
          <p>{t('importSummary', { added: result.added, updated: result.updated, skipped: result.skipped })}</p>
          {result.errors?.length > 0 && (
            <div><span>{t('importErrors')}</span><ul className="mcp-import-error-list">{result.errors.map((e, i) => <li key={i}>{e}</li>)}</ul></div>
          )}
        </div>
      ) : (
        <div className="mcp-form-field">
          <textarea className="config-dialog-text-input mcp-code-input" rows={10} placeholder={IMPORT_PLACEHOLDER}
            value={raw} onChange={(e) => { setRaw(e.target.value); if (error) setError(null); }} />
        </div>
      )}
    </McpDialogShell>
  );
});

export function McpSkillsPage() {
  const t = useMcpT();
  const capabilities = useRuntimeCapabilities();
  const [activeTab, setActiveTab] = useState<PageTab>('mcp');
  const [servers, setServers] = useState<McpServer[]>([]);
  const [skills, setSkills] = useState<SkillEntry[]>([]);
  const [agentClients, setAgentClients] = useState<AgentToolClient[]>([]);
  const [syncConflicts, setSyncConflicts] = useState<AgentToolSyncConflict[]>([]);
  const [importingAgentTools, setImportingAgentTools] = useState(false);
  const [syncErrors, setSyncErrors] = useState<string[]>([]);
  const [writing, setWriting] = useState(false);
  const busyRef = useRef(false);
  const beginWrite = () => {
    if (busyRef.current) return false;
    busyRef.current = true;
    setWriting(true);
    return true;
  };
  const finishWrite = () => { busyRef.current = false; setWriting(false); };
  const [loadState, setLoadState] = useState<{
    serversLoading: boolean; skillsLoading: boolean; serversError: LoadError | null; skillsError: LoadError | null;
  }>({ serversLoading: true, skillsLoading: true, serversError: null, skillsError: null });
  const loadSeqRef = useRef(0);
  const [actionNotice, setActionNotice] = useState<{ tone: NoticeLevel; message: string } | null>(null);
  const [rowErrors, setRowErrors] = useState<Record<string, string>>({});
  const [exportCopied, copyExport] = useTransientCopy(2500);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDivElement>(null);
  const moreButtonRef = useRef<HTMLButtonElement>(null);
  const [selectedServerId, setSelectedServerId] = useState<string | null>(null);
  const [serverSearch, setServerSearch] = useState('');
  const [serverFilter, setServerFilter] = useState<ServerFilter>('all');
  const [manageScope, setManageScope] = useState<ManageScope>('center');
  const [confirmingDeleteServerId, setConfirmingDeleteServerId] = useState<string | null>(null);
  const [serverDialog, setServerDialog] = useState<ServerDialogTarget | null>(null);
  const [importDialogOpen, setImportDialogOpen] = useState(false);
  const [skillSearch, setSkillSearch] = useState('');
  const [skillSourceFilter, setSkillSourceFilter] = useState<SkillSourceFilter>('all');
  const [skillEnabledOnly, setSkillEnabledOnly] = useState(false);
  const [selectedSkillPath, setSelectedSkillPath] = useState<string | null>(null);

  const notify: NotifyFn = useCallback((tone, message) => setActionNotice({ tone, message }), []);

  const loadData = useCallback(async (knownConflicts?: AgentToolSyncConflict[]) => {
    const seq = ++loadSeqRef.current;
    setLoadState({ serversLoading: true, skillsLoading: true, serversError: null, skillsError: null });
    const serversTask = listMcpServers().then((value) => {
      if (seq !== loadSeqRef.current) return;
      const list = Array.isArray(value) ? value : [];
      setServers(list);
      if (list.length > 0) setSelectedServerId((prev) => prev ?? list[0].id);
      setLoadState((prev) => ({ ...prev, serversLoading: false, serversError: null }));
    }).catch((reason: unknown) => {
      if (seq !== loadSeqRef.current) return;
      const missing = isBackendMissingError(reason);
      const serversError: LoadError = {
        tone: missing ? 'warn' : 'error',
        message: missing ? t('backendNotReady') : `${t('loadFailed')}: ${errorMessage(reason)}`,
      };
      setServers([]);
      setLoadState((prev) => ({ ...prev, serversLoading: false, serversError }));
    });
    const skillsTask = listSkills().then((value) => {
      if (seq !== loadSeqRef.current) return;
      setSkills(Array.isArray(value) ? value : []);
      setLoadState((prev) => ({ ...prev, skillsLoading: false, skillsError: null }));
    }).catch((reason: unknown) => {
      if (seq !== loadSeqRef.current) return;
      const skillsError = !isBackendMissingError(reason)
        ? { tone: 'error' as const, message: `${t('loadFailed')}: ${errorMessage(reason)}` }
        : null;
      setSkills([]);
      setLoadState((prev) => ({ ...prev, skillsLoading: false, skillsError }));
    });
    const clientsTask = listAgentToolClients().then((value) => {
      if (seq !== loadSeqRef.current) return;
      setAgentClients(Array.isArray(value) ? value.filter(c => c.installed && c.detected) : []);
    }).catch((error: unknown) => {
      if (seq === loadSeqRef.current) { setAgentClients([]); notify('error', errorMessage(error)); }
    });
    const conflictsTask = (knownConflicts ? Promise.resolve(knownConflicts) : getAgentToolSyncConflicts()).then((value) => {
      if (seq !== loadSeqRef.current) return;
      setSyncConflicts(Array.isArray(value) ? value : []);
    }).catch((error: unknown) => {
      if (seq === loadSeqRef.current) { setSyncConflicts([]); notify('error', errorMessage(error)); }
    });
    await Promise.allSettled([serversTask, skillsTask, clientsTask, conflictsTask]);
  }, [t]);

  useEffect(() => { void loadData(); }, []);

  const scopeClients = useMemo(
    () => agentClients.filter((client) => activeTab === 'mcp' ? client.mcpSupported : client.skillSupported),
    [activeTab, agentClients],
  );
  const activeScopeClient = useMemo(() => {
    const clientId = getScopeClientId(manageScope);
    return clientId ? scopeClients.find((client) => client.id === clientId) ?? null : null;
  }, [manageScope, scopeClients]);
  const activeClientId = activeScopeClient?.id ?? null;
  const effectiveScope: ManageScope = activeScopeClient ? agentScope(activeScopeClient.id) : 'center';
  const scopeItems = useMemo<ScopeItem[]>(() => {
    const items: ScopeItem[] = [{
      value: 'center',
      label: t('centerScope'),
      title: t('centerScopeHint'),
    }];
    for (const client of scopeClients) {
      items.push({
        value: agentScope(client.id),
        label: client.name,
        title: t('agentScopeHint', { name: client.name }),
      });
    }
    return items;
  }, [scopeClients, t]);

  const serverFilterOptions = useMemo(() => {
    const counts: Record<ServerFilter, number> = { all: servers.length, enabled: 0, stdio: 0, http: 0, sse: 0 };
    for (const s of servers) { if (effectiveEnabled(s.enabled, s.clients, activeClientId)) counts.enabled += 1; counts[s.transport] += 1; }
    return SERVER_FILTERS.map((k) => [k, t(k), counts[k]] as [ServerFilter, string, number]);
  }, [activeClientId, servers, t]);

  const skillFilterOptions = useMemo(() => {
    const counts: Record<SkillSourceFilter, number> = { all: skills.length, openclaw: 0, workshop: 0, project: 0, custom: 0 };
    for (const s of skills) counts[s.source] += 1;
    return SKILL_SOURCES.map((k) => [k, t(k === 'all' ? 'all' : SKILL_SOURCE_KEYS[k]), counts[k]] as [SkillSourceFilter, string, number]);
  }, [skills, t]);

  const filteredServers = useMemo(() => {
    const q = serverSearch.trim().toLowerCase();
    return servers.filter((s) =>
      (serverFilter === 'all' || (serverFilter === 'enabled' ? effectiveEnabled(s.enabled, s.clients, activeClientId) : s.transport === serverFilter))
      && (!q || matchesServerQuery(s, q)),
    );
  }, [activeClientId, servers, serverFilter, serverSearch]);

  const selectedServer = useMemo(() => filteredServers.find((s) => s.id === selectedServerId) ?? filteredServers[0] ?? null, [filteredServers, selectedServerId]);

  const filteredSkills = useMemo(() => {
    const q = skillSearch.trim().toLowerCase();
    return skills.filter((s) =>
      (!skillEnabledOnly || effectiveEnabled(s.enabled, s.clients, activeClientId)) && (skillSourceFilter === 'all' || s.source === skillSourceFilter)
      && (!q || [s.name, s.description, s.path].some((v) => (v ?? '').toLowerCase().includes(q))),
    );
  }, [activeClientId, skills, skillSourceFilter, skillEnabledOnly, skillSearch]);

  const selectedSkill = useMemo(() => (selectedSkillPath ? skills.find((s) => s.path === selectedSkillPath) ?? null : null), [skills, selectedSkillPath]);

  const toggleItem = useCallback(async (
    errorKey: string, name: string, nextEnabled: boolean, noticeKey: 'serverToggled' | 'skillToggled',
    apply: (enabled: boolean) => void, persist: (enabled: boolean) => Promise<unknown>,
  ) => {
    if (!beginWrite()) return;
    apply(nextEnabled);
    setRowErrors((prev) => { if (!prev[errorKey]) return prev; const next = { ...prev }; delete next[errorKey]; return next; });
    try {
      await withPreviewFallback(() => persist(nextEnabled), () => undefined);
      notify('success', t(noticeKey, { name, status: t(nextEnabled ? 'enabled' : 'disabled') }));
    } catch (err) {
      apply(!nextEnabled);
      const errText = errorMessage(err) || t('toggleFailed');
      notify('error', `${t('toggleFailed')}: ${errText}`);
      setRowErrors((prev) => ({ ...prev, [errorKey]: errText }));
    } finally { finishWrite(); }
  }, [notify, t]);

  const handleToggleServer = useCallback((s: McpServer) => {
    void toggleItem(s.id, s.name, !s.enabled, 'serverToggled',
      (enabled) => setServers((p) => p.map((x) => (x.id === s.id ? { ...x, enabled } : x))),
      (enabled) => setMcpServerEnabled(s.id, enabled));
  }, [toggleItem]);

  const handleToggleSkill = useCallback((s: SkillEntry) => {
    void toggleItem(s.path, s.name, !s.enabled, 'skillToggled',
      (enabled) => setSkills((p) => p.map((x) => (x.path === s.path ? { ...x, enabled } : x))),
      (enabled) => setSkillEnabled(s.path, enabled));
  }, [toggleItem]);

  const handleServerClientToggle = useCallback(async (server: McpServer, client: string, enabled: boolean) => {
    if (!beginWrite()) return;
    try {
      const saved = await setMcpServerClientEnabled(server.id, client, enabled);
      setServers(prev => prev.map(item => item.id === saved.id ? saved : item));
      notify('success', t('serverToggled', { name: server.name, status: t(enabled ? 'enabled' : 'disabled') }));
    } catch (err) {
      notify('error', errorMessage(err));
    } finally { finishWrite(); }
  }, [notify, t]);

  const handleSkillClientToggle = useCallback(async (skill: SkillEntry, client: string, enabled: boolean) => {
    if (!beginWrite()) return;
    try {
      const saved = await setSkillClientEnabled(skill.path, client, enabled);
      setSkills(prev => prev.map(item => item.path === saved.path ? { ...saved, id: item.id } : item));
      notify('success', t('skillToggled', { name: skill.name, status: t(enabled ? 'enabled' : 'disabled') }));
    } catch (err) {
      notify('error', errorMessage(err));
    } finally { finishWrite(); }
  }, [notify, t]);

  const handleResolveConflict = useCallback(async (conflict: AgentToolSyncConflict, source: 'center' | 'agent') => {
    if (!beginWrite()) return;
    try {
      if (conflict.kind === 'mcp') {
        const saved = await resolveMcpSyncConflict(conflict.id, conflict.client, source, conflict.revision);
        setServers((prev) => prev.map((item) => item.id === saved.id ? saved : item));
      } else {
        const saved = await resolveSkillSyncConflict(conflict.id, conflict.client, source, conflict.revision);
        setSkills((prev) => prev.map((item) => item.path === saved.path ? saved : item));
      }
      notify('success', t('conflictResolved', { name: conflict.name, client: conflict.clientName }));
      await loadData();
    } catch (err) {
      notify('error', `${t('conflictResolveFailed')}: ${errorMessage(err)}`);
      await loadData();
    } finally { finishWrite(); }
  }, [loadData, notify, t]);

  const handleAutoImport = useCallback(async () => {
    if (!beginWrite()) return;
    setSyncErrors([]);
    setImportingAgentTools(true);
    try {
      const result = await autoImportAgentTools();
      setSyncErrors(result.errors ?? []);
      setSyncConflicts(Array.isArray(result.conflictItems) ? result.conflictItems : []);
      const parts = [t('autoImportSummary', {
        added: result.added, pulled: result.pulled ?? 0, pushed: result.pushed ?? 0,
        updated: result.updated, clients: result.clients.length,
      })];
      if ((result.conflicts?.length ?? 0) > 0) {
        parts.push(t('autoImportConflicts', { count: result.conflicts.length }));
      }
      if (result.errors.length > 0) {
        parts.push(t('autoImportPartial', { count: result.errors.length }));
      }
      if ((result.conflicts?.length ?? 0) > 0 || result.errors.length > 0) {
        notify('warn', parts.join(' '));
      } else {
        notify('success', parts.join(' '));
      }
      await loadData(result.conflictItems);
    } catch (err) { notify('error', errorMessage(err)); }
    finally { setImportingAgentTools(false); finishWrite(); }
  }, [loadData, notify, t]);

  const handleDeleteServer = useCallback(async (id: string) => {
    if (!beginWrite()) return;
    try {
      await withPreviewFallback(() => deleteMcpServer(id), () => undefined);
      setServers((prev) => prev.filter((s) => s.id !== id));
      setSelectedServerId((curr) => (curr === id ? null : curr));
      setConfirmingDeleteServerId(null);
      setSyncConflicts(prev => prev.filter(c => c.kind !== 'mcp' || c.id !== id));
      notify('success', t('serverDeleted'));
    } catch (err) { notify('error', errorMessage(err)); }
    finally { finishWrite(); }
  }, [notify, t]);

  const serverActions = useMemo<ServerActions>(() => ({
    select: (id) => { setSelectedServerId(id); setConfirmingDeleteServerId(null); },
    edit: (server) => setServerDialog({ mode: 'edit', server }),
    duplicate: (server) => setServerDialog({ mode: 'add', server, duplicate: true }),
    requestDelete: (id) => { setSelectedServerId(id); setConfirmingDeleteServerId(id); },
    confirmDeleteStart: setConfirmingDeleteServerId,
    confirmDeleteCancel: () => setConfirmingDeleteServerId(null),
    deleteServer: (id) => void handleDeleteServer(id),
    toggle: handleToggleServer,
  }), [handleDeleteServer, handleToggleServer]);

  const handleOpenFolder = useCallback(async () => {
    try { await openMcpSkillsDirectory(); } catch (err) { notify('error', `${t('openFolderFailed')}: ${errorMessage(err)}`); }
  }, [notify, t]);

  const handleExport = useCallback(async () => {
    try {
      await copyExport(await withPreviewFallback(exportMcpServersJson, () => formatExportMcpServers(servers)));
      notify('success', t('copied'));
    } catch (err) { notify('error', `${t('exportFailed')}: ${errorMessage(err)}`); }
  }, [servers, copyExport, notify, t]);

  const handleServerSaved = useCallback((saved: McpServer) => {
    setServers((prev) => { const i = prev.findIndex((s) => s.id === saved.id); return i >= 0 ? prev.map((s, idx) => (idx === i ? saved : s)) : [...prev, saved]; });
    if ((serverFilter === 'enabled' && !saved.enabled) || (serverFilter !== 'all' && serverFilter !== 'enabled' && saved.transport !== serverFilter)) setServerFilter('all');
    const q = serverSearch.trim().toLowerCase();
    if (q && !matchesServerQuery(saved, q)) setServerSearch('');
    setSelectedServerId(saved.id);
    setServerDialog(null);
    notify('success', t('serverSaved'));
  }, [serverFilter, serverSearch, notify, t]);

  const handleRetry = useCallback(() => void loadData(), [loadData]);
  const handleCloseSkill = useCallback(() => setSelectedSkillPath(null), []);
  const handleCloseServerDialog = useCallback(() => setServerDialog(null), []);
  const handleCloseImportDialog = useCallback(() => setImportDialogOpen(false), []);
  const handleLocalImport = useCallback((nextServers: McpServer[]) => {
    setServers(nextServers);
    if (nextServers.length > 0) setSelectedServerId((prev) => prev ?? nextServers[0].id);
  }, []);

  const tabItems = useMemo(() => [
    { value: 'mcp' as const, id: 'mcp-subpage-tab-servers', panelId: 'mcp-panel-servers', label: `${t('tabMcp')} (${servers.length})` },
    { value: 'skills' as const, id: 'mcp-subpage-tab-skills', panelId: 'mcp-panel-skills', label: `${t('tabSkills')} (${skills.length})` },
  ], [t, servers.length, skills.length]);

  const moreItems = useMemo(() => [{
    key: 'openFolder', label: t('openFolder'), icon: <FolderOpen size={14} aria-hidden="true" />, onSelect: () => void handleOpenFolder(),
  }], [t, handleOpenFolder]);

  return (
    <div className="mcp-skills-page" aria-busy={writing}>
      <header className="mcp-header">
        <div className="mcp-header-title"><h1>{t('title')}</h1></div>
        <nav className="mcp-nav-bar" aria-label={t('title')}>
          <Tabs variant="segmented" value={activeTab} onChange={setActiveTab} items={tabItems} />
        </nav>
      </header>

      {scopeClients.length > 0 && (
        <section className="mcp-agent-scope-bar" aria-label={t('agentScope')}>
          <div className="mcp-agent-scope-copy">
            <span className="mcp-agent-scope-title">{t('agentScope')}</span>
            <span className="mcp-agent-scope-hint">
              {activeScopeClient ? t('agentScopeHint', { name: activeScopeClient.name }) : t('centerScopeHint')}
            </span>
          </div>
          <SegmentedControl className="mcp-agent-scope-tabs" aria-label={t('agentScope')} value={effectiveScope}
            onChange={setManageScope} items={scopeItems} disabled={writing} />
        </section>
      )}

      {actionNotice && (
        <div className="mcp-action-notice-wrap">
          <Notice tone={actionNotice.tone} variant="box" onDismiss={() => setActionNotice(null)}>{actionNotice.message}</Notice>
        </div>
      )}

      {syncErrors.length > 0 && (
        <details className="mcp-sync-errors">
          <summary>{t('syncDetails')} ({syncErrors.length})</summary>
          <ul className="mcp-import-error-list">{syncErrors.map((item, index) => <li key={index}>{item}</li>)}</ul>
        </details>
      )}
      {syncConflicts.length > 0 && (
        <div className="mcp-action-notice-wrap">
          <Notice tone="warn" variant="box">
            <div className="mcp-conflict-summary">
              <span>{t('autoImportConflicts', { count: syncConflicts.length })}</span>
              <div className="mcp-conflict-list" inert={writing}>
                {syncConflicts.map((conflict) => (
                  <div key={`${conflict.kind}:${conflict.id}:${conflict.client}`} className="mcp-conflict-strip">
                    <span className="mcp-conflict-text">{conflict.message}<small>{conflict.agentSummary} · {conflict.centerSummary}</small></span>
                    <div className="mcp-conflict-actions">
                      <button type="button" className="secondary-button compact-button" onClick={() => void handleResolveConflict(conflict, 'agent')}>{t('conflictUseAgent')}</button>
                      <button type="button" className="secondary-button compact-button" onClick={() => void handleResolveConflict(conflict, 'center')}>{t('conflictKeepCenter')}</button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </Notice>
        </div>
      )}

      {activeTab === 'mcp' && (
        <div id="mcp-panel-servers" role="tabpanel" aria-labelledby="mcp-subpage-tab-servers">
          <div className="mcp-servers-container" inert={writing && !importingAgentTools}>
            <aside className="mcp-servers-sidebar">
              <div className="mcp-sidebar-top">
                <SearchBox value={serverSearch} onChange={setServerSearch} placeholderKey="searchServersPlaceholder" />
                <button type="button" className="primary-button" disabled={writing} onClick={() => setServerDialog({ mode: 'add' })}>
                  <Plus size={15} aria-hidden="true" /><span>{t('addServer')}</span>
                </button>
              </div>
              <div className="mcp-header-actions">
                <button type="button" className="secondary-button ghost" title={t('syncHint')} disabled={writing} onClick={() => void handleAutoImport()}>
                  <RotateCw size={14} className={importingAgentTools ? 'mcp-spin' : undefined} aria-hidden="true" />
                  <span>{t(importingAgentTools ? 'syncing' : 'autoImport')}</span>
                </button>
                <button type="button" className="secondary-button ghost" disabled={writing} onClick={() => setImportDialogOpen(true)}>
                  <Upload size={14} aria-hidden="true" /><span>{t('import')}</span>
                </button>
                <button type="button" className="secondary-button ghost" onClick={() => void handleExport()}>
                  {exportCopied ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                  <span>{t(exportCopied ? 'copied' : 'export')}</span>
                </button>
                {capabilities.canOpenFileManager ? (
                  <div className="mcp-more-menu-wrap" ref={moreMenuRef}>
                    <button ref={moreButtonRef} type="button" className="secondary-button compact-button"
                      aria-haspopup="menu" aria-expanded={moreOpen} onClick={() => setMoreOpen((v) => !v)}
                      onKeyDown={(e) => { if (!moreOpen && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) { e.preventDefault(); setMoreOpen(true); } }}>
                      <span>{t('more')}</span><ChevronDown size={13} aria-hidden="true" />
                    </button>
                    <DropdownMenu open={moreOpen}
                      onClose={(restore) => { setMoreOpen(false); if (restore) moreButtonRef.current?.focus(); }}
                      triggerRef={moreButtonRef} containerRef={moreMenuRef} ariaLabel={t('more')}
                      className="mcp-more-dropdown surface-panel" itemClassName="mcp-menu-item" items={moreItems} />
                  </div>
                ) : null}
              </div>
              {servers.length > 0 && (
                <>
                  <FilterChips ariaLabel={t('serverFilter')} value={serverFilter} onChange={setServerFilter} options={serverFilterOptions} />
                  <div className="mcp-list-meta-bar"><span>{t('serverCount', { count: filteredServers.length, total: servers.length })}</span></div>
                </>
              )}
              <div className="mcp-server-list" role="list" inert={importingAgentTools}>
                <ListSection loading={loadState.serversLoading} skeleton={{ wrap: 'mcp-skeleton-list', item: 'mcp-skeleton-row', count: 4 }}
                  error={loadState.serversError} onRetry={handleRetry} total={servers.length} filtered={filteredServers.length}
                  empty={{
                    icon: <Blocks size={28} />, title: 'noServers', hint: 'noServersHint',
                    action: <button type="button" className="primary-button" onClick={() => setServerDialog({ mode: 'add' })}><Plus size={14} aria-hidden="true" /><span>{t('addServer')}</span></button>,
                  }}
                  noMatch={{ title: 'noSearchResults', hint: 'noSearchResultsHint', onReset: () => { setServerSearch(''); setServerFilter('all'); } }}>
                  {filteredServers.map((server) => (
                    <ServerRow key={server.id} server={server} selected={selectedServer?.id === server.id} rowError={rowErrors[server.id]} actions={serverActions}
                      clients={scopeClients} scopeClient={activeScopeClient} conflicts={syncConflicts} onClientToggle={handleServerClientToggle} />
                  ))}
                </ListSection>
              </div>
            </aside>

            <main className="mcp-servers-detail" inert={importingAgentTools}>
              {loadState.serversLoading ? (
                <div className="mcp-detail-skeleton surface-panel" aria-busy="true">
                  <span className="sr-only">{t('loading')}</span>
                  <div className="mcp-skeleton-header"><div className="mcp-skeleton-bar" /><div className="mcp-skeleton-bar" /></div>
                  <div className="mcp-skeleton-bar mcp-skeleton-bar--lead" />
                  <div className="mcp-skeleton-divider" />
                  <div className="mcp-skeleton-grid"><SkeletonItems count={6} className="mcp-skeleton-bar" /></div>
                </div>
              ) : selectedServer ? (
                <ServerDetailPanel server={selectedServer} clients={agentClients} conflicts={syncConflicts} confirmingDelete={confirmingDeleteServerId === selectedServer.id} actions={serverActions} onClientToggle={(server, client, enabled) => void handleServerClientToggle(server, client, enabled)} onResolveConflict={(conflict, source) => void handleResolveConflict(conflict, source)} />
              ) : (
                <div className="mcp-detail-placeholder surface-panel">
                  <p className="mcp-placeholder-text">{t(servers.length === 0 ? 'noServersDetailHint' : 'selectServerHint')}</p>
                </div>
              )}
            </main>
          </div>
        </div>
      )}

      {activeTab === 'skills' && (
        <div id="mcp-panel-skills" role="tabpanel" aria-labelledby="mcp-subpage-tab-skills">
          <div className="skills-view-wrapper">
            <div className="skills-toolbar">
              <div className="skills-toolbar-left">
                <SearchBox value={skillSearch} onChange={setSkillSearch} placeholderKey="searchSkillsPlaceholder" />
                {skills.length > 0 && <FilterChips ariaLabel={t('skillSource')} value={skillSourceFilter} onChange={setSkillSourceFilter} options={skillFilterOptions} />}
              </div>
              <div className="skills-toolbar-right">
                <button type="button" className="secondary-button ghost" title={t('syncHint')} disabled={writing} onClick={() => void handleAutoImport()}>
                  <RotateCw size={14} className={importingAgentTools ? 'mcp-spin' : undefined} aria-hidden="true" />
                  <span>{t(importingAgentTools ? 'syncing' : 'autoImport')}</span>
                </button>
                {capabilities.canOpenFileManager && (
                  <button type="button" className="secondary-button ghost" onClick={() => void handleOpenFolder()}>
                    <FolderOpen size={14} aria-hidden="true" /><span>{t('openFolder')}</span>
                  </button>
                )}
                {skills.length > 0 && (
                  <>
                    <span className="skills-count-text">{t('skillsCount', { count: filteredSkills.length, total: skills.length })}</span>
                    <Switch checked={skillEnabledOnly} size="sm" label={t('enabledOnly')} onChange={(e) => setSkillEnabledOnly(e.target.checked)} />
                  </>
                )}
              </div>
            </div>
            <div inert={writing} className={`skills-content-wrap${selectedSkill ? ' skills-split-container' : ''}`}>
              <div className={selectedSkill ? 'skills-split-list' : undefined}>
                <ListSection loading={loadState.skillsLoading} skeleton={{ wrap: 'skills-grid', item: 'mcp-skeleton-card', count: 6 }}
                  error={loadState.skillsError} spacedError onRetry={handleRetry} total={skills.length} filtered={filteredSkills.length}
                  empty={{
                    icon: <Sparkles size={36} />, title: 'noSkills', hint: 'noSkillsHint',
                    action: capabilities.canOpenFileManager ? (
                      <button type="button" className="primary-button" onClick={() => void handleOpenFolder()}>
                        <FolderOpen size={14} aria-hidden="true" /><span>{t('openFolder')}</span>
                      </button>
                    ) : undefined,
                  }}
                  noMatch={{ title: 'noSkillSearchResults', hint: 'noSkillSearchResultsHint', onReset: () => { setSkillSearch(''); setSkillSourceFilter('all'); setSkillEnabledOnly(false); } }}>
                  <div className="skills-grid" role="list">
                    {filteredSkills.map((skill) => (
                      <SkillCard key={skill.path} skill={skill} selected={selectedSkill?.path === skill.path}
                        rowError={rowErrors[skill.path]} clients={scopeClients} scopeClient={activeScopeClient} conflicts={syncConflicts}
                        onSelect={setSelectedSkillPath} onToggle={handleToggleSkill} onClientToggle={handleSkillClientToggle} />
                    ))}
                  </div>
                </ListSection>
              </div>
              {selectedSkill && <SkillDetailPanel skill={selectedSkill} clients={agentClients} conflicts={syncConflicts} rowError={rowErrors[selectedSkill.path]} onClose={handleCloseSkill} onToggle={handleToggleSkill} onClientToggle={(skill, client, enabled) => void handleSkillClientToggle(skill, client, enabled)} onResolveConflict={(conflict, source) => void handleResolveConflict(conflict, source)} />}
            </div>
          </div>
        </div>
      )}

      {serverDialog && <ServerFormDialog target={serverDialog} servers={servers} clients={agentClients} onClose={handleCloseServerDialog} onSaved={handleServerSaved} onNotify={notify} />}
      {importDialogOpen && <ImportServersDialog servers={servers} onClose={handleCloseImportDialog} onReload={handleRetry} onLocalImport={handleLocalImport} onNotify={notify} />}
    </div>
  );
}
