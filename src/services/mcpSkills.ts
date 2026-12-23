import { invoke as rpc } from './platform';
import { readAgentConfigDirectories } from './agentConfigDirectories';
import { readJsonStorage } from './storage';

const invoke = <T>(command: string, args?: Record<string, unknown>) => {
  const raw = readJsonStorage<unknown>('cpa-gui.agent-executable-paths.v1', {});
  const executableOverrides = Object.fromEntries(
    Object.entries(raw && typeof raw === 'object' ? raw : {}).filter(([, value]) => typeof value === 'string' && value.trim()),
  );
  return rpc<T>(command, {
    ...args,
    options: { configDirectories: readAgentConfigDirectories(), executableOverrides },
  });
};

export type McpTransport = 'stdio' | 'sse' | 'http';
export type SkillSource = 'openclaw' | 'project' | 'workshop' | 'custom';
export type ImportResult = { added: number; updated: number; skipped: number; errors: string[] };

export type McpServer = {
  id: string; name: string; transport: McpTransport; command: string | null; args: string[];
  env: Record<string, string>; url: string | null; headers: Record<string, string>;
  enabled: boolean; description: string | null; clients: Record<string, boolean>; clientNames?: Record<string, string>;
};

export type SkillEntry = {
  id: string; name: string; description: string; path: string; root: string;
  source: SkillSource; enabled: boolean; fileCount: number; clients: Record<string, boolean>;
};

export type AgentToolClient = {
  id: string; name: string; installed: boolean; detected: boolean; configPaths: string[];
  mcpSupported: boolean; skillSupported: boolean; skillsPath: string | null;
};

export type AgentToolDetection = {
  clients: AgentToolClient[];
  mcpServers: Array<{ key: string; client: string; configPath: string; server: McpServer }>;
  skills: Array<{ key: string; client: string; name: string; path: string; description: string; enabled: boolean; hash: string }>;
  errors: string[];
};

export type AgentToolSyncConflict = {
  kind: 'mcp' | 'skill';
  id: string;
  name: string;
  client: string;
  clientName: string;
  message: string;
  agentSummary: string;
  centerSummary: string;
  revision: string;
};

export type AgentToolImportResult = {
  added: number;
  updated: number;
  pulled: number;
  pushed: number;
  skipped: number;
  errors: string[];
  conflicts: string[];
  conflictItems: AgentToolSyncConflict[];
  clients: AgentToolClient[];
};

const MISSING_CMD_PATTERNS = ['not implemented', 'unknown command', 'cannot find command'] as const;

export const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));
export const isPreviewCommandMissing = (error: unknown): boolean => {
  const lower = errorMessage(error).toLowerCase();
  return MISSING_CMD_PATTERNS.some((p) => lower.includes(p));
};
export const isBackendMissingError = (error: unknown): boolean =>
  isPreviewCommandMissing(error) || errorMessage(error).toLowerCase().includes('not found');

export const createEmptyMcpServer = (): McpServer => ({
  id: '', name: '', transport: 'stdio', command: '', args: [], env: {}, url: '', headers: {}, enabled: true, description: '', clients: {},
});

export const listMcpServers = () => invoke<McpServer[]>('list_mcp_servers');
export const saveMcpServer = (server: McpServer) => invoke<McpServer>('save_mcp_server', { server });
export const deleteMcpServer = (id: string) => invoke<void>('delete_mcp_server', { id });
export const setMcpServerEnabled = (id: string, enabled: boolean) => invoke<McpServer>('set_mcp_server_enabled', { id, enabled });
export const setMcpServerClientEnabled = (id: string, client: string, enabled: boolean) => invoke<McpServer>('set_mcp_server_client_enabled', { id, client, enabled });
export const importMcpServersJson = (raw: string) => invoke<ImportResult>('import_mcp_servers_json', { raw });
export const exportMcpServersJson = () => invoke<string>('export_mcp_servers_json');
export const listSkills = () => invoke<SkillEntry[]>('list_skills');
export const setSkillEnabled = (path: string, enabled: boolean, clients?: Record<string, boolean>) => invoke<SkillEntry>('set_skill_enabled', { path, enabled, ...(clients ? { clients } : {}) });
export const setSkillClientEnabled = (path: string, client: string, enabled: boolean) => invoke<SkillEntry>('set_skill_client_enabled', { path, client, enabled });
export const resolveMcpSyncConflict = (id: string, client: string, source: 'center' | 'agent', revision: string) => invoke<McpServer>('resolve_mcp_sync_conflict', { id, client, source, revision });
export const resolveSkillSyncConflict = (path: string, client: string, source: 'center' | 'agent', revision: string) => invoke<SkillEntry>('resolve_skill_sync_conflict', { path, client, source, revision });
export const getAgentToolSyncConflicts = () => invoke<AgentToolSyncConflict[]>('get_agent_tool_sync_conflicts_command');
export const listAgentToolClients = () => invoke<AgentToolClient[]>('list_agent_tool_clients_command');
export const detectAgentTools = () => invoke<AgentToolDetection>('detect_agent_tools_command');
export const autoImportAgentTools = () => invoke<AgentToolImportResult>('auto_import_agent_tools_command');
export const openMcpSkillsDirectory = () => invoke<void>('open_mcp_skills_directory');

export async function getSkillDetail(path: string): Promise<string> {
  const res = await invoke<string | { content?: string; markdown?: string; body?: string }>('get_skill_detail', { path });
  return typeof res === 'string' ? res : res?.content ?? res?.markdown ?? res?.body ?? '';
}
