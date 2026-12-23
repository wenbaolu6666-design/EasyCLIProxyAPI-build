use crate::agent_skills::{
    invalidate_skill_hash_cache, load_skill_client_targets, load_skill_states, scan_root,
    should_skip_skill_tree_dir, skill_content_hash, skill_tree_hash_cached,
    sync_skill_enabled_to_openclaw_at_path, write_skill_client_targets, write_skill_states,
};
use crate::mcp_servers::{
    generate_slug, normalize_server, read_servers_from_path, validate_server_for_save,
    write_servers_to_path, McpServer,
};
use crate::{deduplicate_with, home_directory};
use ecpa_agents::agent_config_paths;
mod context;
use context::{detect_agent_tool_clients, installed, invalidate_config, skill_config};
pub(crate) use context::{observe, write_config};
pub(crate) use context::{with_tools, ToolOptions};
use ecpa_core::{core_base_dir, AgentClient, ALL_AGENT_CLIENTS};
use ecpa_runtime::sha256_bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolClient {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub detected: bool,
    pub config_paths: Vec<String>,
    pub mcp_supported: bool,
    pub skill_supported: bool,
    pub skills_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetectedMcpServer {
    pub key: String,
    pub client: String,
    pub config_path: String,
    pub server: McpServer,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetectedSkill {
    pub key: String,
    pub client: String,
    pub name: String,
    pub path: String,
    pub description: String,
    pub enabled: bool,
    pub hash: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolDetection {
    pub clients: Vec<AgentToolClient>,
    pub mcp_servers: Vec<DetectedMcpServer>,
    pub skills: Vec<DetectedSkill>,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolSyncConflict {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub client: String,
    pub client_name: String,
    pub message: String,
    pub agent_summary: String,
    pub center_summary: String,
    pub revision: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolImportResult {
    pub added: usize,
    pub updated: usize,
    pub pulled: usize,
    pub pushed: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub conflicts: Vec<String>,
    pub conflict_items: Vec<AgentToolSyncConflict>,
    pub clients: Vec<AgentToolClient>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolSyncSnapshot {
    #[serde(default)]
    pub agent_hash: String,
    #[serde(default)]
    pub center_hash: String,
    #[serde(default)]
    pub agent_enabled: bool,
    #[serde(default)]
    pub center_enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolSyncState {
    #[serde(default)]
    pub mcp: BTreeMap<String, BTreeMap<String, AgentToolSyncSnapshot>>,
    #[serde(default)]
    pub skills: BTreeMap<String, BTreeMap<String, AgentToolSyncSnapshot>>,
}

const ABSENT_HASH: &str = "absent";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncAction {
    None,
    ImportToCenter,
    PushToAgent,
    Conflict,
    Converged,
}

fn sync_action(
    agent_hash: &str,
    center_hash: &str,
    agent_enabled: bool,
    center_enabled: bool,
    snapshot: Option<&AgentToolSyncSnapshot>,
) -> SyncAction {
    let Some(snapshot) = snapshot else {
        return if agent_hash == center_hash && agent_enabled == center_enabled {
            SyncAction::Converged
        } else {
            SyncAction::Conflict
        };
    };
    let agent_changed =
        agent_hash != snapshot.agent_hash || agent_enabled != snapshot.agent_enabled;
    let center_changed =
        center_hash != snapshot.center_hash || center_enabled != snapshot.center_enabled;
    match (agent_changed, center_changed) {
        (false, false) => SyncAction::None,
        (true, false) => SyncAction::ImportToCenter,
        (false, true) => SyncAction::PushToAgent,
        (true, true) if agent_hash == center_hash && agent_enabled == center_enabled => {
            SyncAction::Converged
        }
        (true, true) => SyncAction::Conflict,
    }
}

fn agent_tool_sync_state_path() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join("agent-tool-sync.json"))
}

pub(crate) fn load_agent_tool_sync_state() -> Result<AgentToolSyncState, String> {
    let path = agent_tool_sync_state_path()?;
    match fs::read(&path) {
        Ok(content) => {
            observe(&path, Some(&content));
            serde_json::from_slice(&content)
                .map_err(|error| format!("Failed to parse {}: {error}", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            observe(&path, None);
            Ok(AgentToolSyncState::default())
        }
        Err(error) => Err(format!("Failed to read {}: {error}", path.display())),
    }
}

pub(crate) fn write_agent_tool_sync_state(state: &AgentToolSyncState) -> Result<(), String> {
    let path = agent_tool_sync_state_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create directory {}: {error}", parent.display()))?;
    }
    let content = serde_json::to_vec_pretty(state).map_err(|error| error.to_string())?;
    write_config(&path, &content)
}

const EXTRA_CLIENTS: [(&str, &str); 1] = [("gemini-cli", "Gemini CLI")];

fn client_ids() -> Vec<&'static str> {
    ALL_AGENT_CLIENTS
        .iter()
        .map(|client| client.id())
        .chain(EXTRA_CLIENTS.iter().map(|(id, _)| *id))
        .collect()
}

fn client_name(id: &str) -> Option<&'static str> {
    ALL_AGENT_CLIENTS
        .iter()
        .find(|client| client.id() == id)
        .map(|client| client.name())
        .or_else(|| {
            EXTRA_CLIENTS
                .iter()
                .find(|(candidate, _)| *candidate == id)
                .map(|(_, name)| *name)
        })
}

fn zcode_mcp_config_path(home: &Path) -> PathBuf {
    agent_config_paths(AgentClient::ZCode, home)
        .into_iter()
        .next()
        .and_then(|path| {
            path.parent()
                .and_then(Path::parent)
                .map(|dir| dir.join("cli/config.json"))
        })
        .unwrap_or_else(|| home.join(".zcode/cli/config.json"))
}

fn client_config_paths(home: &Path, id: &str) -> Vec<PathBuf> {
    let mut paths = match id {
        "gemini-cli" => vec![home.join(".gemini").join("settings.json")],
        "antigravity-cli" => vec![home.join(".gemini/config/mcp_config.json")],
        "zcode" => {
            let mut paths = vec![zcode_mcp_config_path(home)];
            paths.extend(agent_config_paths(AgentClient::ZCode, home));
            paths
        }
        "claude-code" => {
            let mut paths = vec![home.join(".claude.json")];
            paths.extend(agent_config_paths(AgentClient::ClaudeCode, home));
            paths
        }
        "claude-desktop" => agent_config_paths(AgentClient::ClaudeDesktop, home)
            .into_iter()
            .filter(|path| {
                path.file_name().and_then(|name| name.to_str())
                    == Some("claude_desktop_config.json")
            })
            .collect(),
        _ => AgentClient::parse(id)
            .map(|client| agent_config_paths(client, home))
            .unwrap_or_default(),
    };
    paths.dedup();
    paths
}

pub(crate) fn client_skills_path(home: &Path, id: &str) -> Option<PathBuf> {
    match id {
        "codex" => Some(ecpa_agents::codex_configuration_directory(home).join("skills")),
        "claude-code" => agent_config_paths(AgentClient::ClaudeCode, home)
            .into_iter()
            .next()
            .and_then(|path| path.parent().map(|dir| dir.join("skills"))),
        "opencode" | "openclaw" => client_config_path(home, id)
            .ok()?
            .parent()
            .map(|dir| dir.join("skills")),
        "antigravity-cli" => Some(home.join(".gemini/config/skills")),
        "zcode" => zcode_mcp_config_path(home)
            .parent()
            .and_then(Path::parent)
            .map(|dir| dir.join("skills")),
        "gemini-cli" => Some(home.join(".gemini").join("skills")),
        _ => None,
    }
}

pub(crate) fn client_skill_roots(home: &Path, id: &str) -> Vec<PathBuf> {
    if id == "antigravity-cli" {
        return vec![
            home.join(".gemini/config/skills"),
            home.join(".agents/skills"),
            home.join(".gemini/antigravity-cli/skills"),
            home.join(".gemini/skills"),
        ];
    }
    if id == "codex" {
        let mut roots: Vec<_> = client_skills_path(home, id).into_iter().collect();
        roots.push(home.join(".agents/skills"));
        return roots;
    }
    if id == "openclaw" {
        let base = client_config_path(home, id)
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| home.join(".openclaw"));
        let mut roots = vec![base.join("skills"), base.join("plugin-skills")];
        if let Ok(entries) = fs::read_dir(base.join("agents")) {
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_type()
                        .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
                })
                .map(|entry| entry.path())
                .collect();
            dirs.sort();
            roots.extend(
                dirs.into_iter()
                    .map(|dir| dir.join("agent/workshop-skills")),
            );
        }
        roots
    } else {
        client_skills_path(home, id).into_iter().collect()
    }
}

fn client_supports_mcp(id: &str) -> bool {
    matches!(
        id,
        "codex"
            | "opencode"
            | "openclaw"
            | "claude-code"
            | "claude-desktop"
            | "antigravity-cli"
            | "gemini-cli"
            | "zcode"
    )
}

fn client_supports_skills(id: &str) -> bool {
    matches!(
        id,
        "codex"
            | "opencode"
            | "openclaw"
            | "claude-code"
            | "antigravity-cli"
            | "zcode"
            | "gemini-cli"
    )
}

fn client_has_native_mcp_enabled(id: &str) -> bool {
    matches!(
        id,
        "codex" | "opencode" | "openclaw" | "zcode" | "antigravity-cli" | "gemini-cli"
    )
}

fn client_has_native_skill_enabled(id: &str) -> bool {
    matches!(id, "codex" | "openclaw")
}

fn display_client_name(id: &str) -> String {
    client_name(id).unwrap_or(id).to_string()
}

fn sync_path_key(path: &Path) -> String {
    portable_path_string(path)
}

fn find_skill_snapshot<'a>(
    state: &'a AgentToolSyncState,
    skill_path: &Path,
    client: &str,
) -> Option<&'a AgentToolSyncSnapshot> {
    let key = sync_path_key(skill_path);
    state
        .skills
        .get(&key)
        .or_else(|| {
            if cfg!(windows) {
                state
                    .skills
                    .iter()
                    .find(|(candidate, _)| candidate.eq_ignore_ascii_case(&key))
                    .map(|(_, map)| map)
            } else {
                None
            }
        })
        .and_then(|clients| clients.get(client))
}

fn set_skill_snapshot(
    state: &mut AgentToolSyncState,
    skill_path: &Path,
    client: &str,
    snapshot: AgentToolSyncSnapshot,
) {
    let key = sync_path_key(skill_path);
    let actual_key = if cfg!(windows) {
        state
            .skills
            .keys()
            .find(|candidate| candidate.eq_ignore_ascii_case(&key))
            .cloned()
            .unwrap_or(key)
    } else {
        key
    };
    state
        .skills
        .entry(actual_key)
        .or_default()
        .insert(client.to_string(), snapshot);
}

fn find_skill_target_key<'a>(
    targets: &'a BTreeMap<String, BTreeMap<String, bool>>,
    skill_path: &Path,
) -> Option<&'a String> {
    let raw = skill_path.to_string_lossy();
    let portable = portable_path_string(skill_path);
    targets.keys().find(|candidate| {
        if candidate.as_str() == raw.as_ref() {
            return true;
        }
        let cand_portable = portable_path_string(Path::new(candidate));
        if cfg!(windows) {
            cand_portable.eq_ignore_ascii_case(&portable)
        } else {
            cand_portable == portable
        }
    })
}

fn find_skill_bool_key<'a>(
    states: &'a BTreeMap<String, bool>,
    skill_path: &Path,
) -> Option<&'a String> {
    let raw = skill_path.to_string_lossy();
    let portable = portable_path_string(skill_path);
    states.keys().find(|candidate| {
        if candidate.as_str() == raw.as_ref() {
            return true;
        }
        let cand_portable = portable_path_string(Path::new(candidate));
        if cfg!(windows) {
            cand_portable.eq_ignore_ascii_case(&portable)
        } else {
            cand_portable == portable
        }
    })
}

fn probe_clients() -> Result<Vec<AgentToolClient>, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut clients = Vec::new();
    for id in client_ids() {
        let Some(name) = client_name(id) else {
            continue;
        };
        if !client_supports_mcp(id) && !client_supports_skills(id) {
            continue;
        }
        let mut paths = client_config_paths(&home, id);
        if id == "antigravity-cli" {
            paths.push(home.join(".gemini/antigravity-cli/settings.json"));
        }
        let existing: Vec<PathBuf> = paths
            .iter()
            .filter(|path| path.is_file())
            .cloned()
            .collect();
        if existing.is_empty() {
            continue;
        }
        let installed = installed(&home, id);
        if !installed {
            continue;
        }
        clients.push(AgentToolClient {
            id: id.to_string(),
            name: name.to_string(),
            installed,
            detected: true,
            // Only read from the same MCP file that mutations will update.
            config_paths: vec![client_config_path(&home, id)?
                .to_string_lossy()
                .into_owned()],
            mcp_supported: client_supports_mcp(id),
            skill_supported: client_supports_skills(id),
            skills_path: client_skills_path(&home, id)
                .map(|path| path.to_string_lossy().into_owned()),
        });
    }
    clients.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(clients)
}

pub(crate) fn validate_mcp_client(client: &str) -> Result<(), String> {
    if !client_supports_mcp(client) {
        return Err(format!("MCP synchronization is not supported for {client}"));
    }
    let clients = detect_agent_tool_clients()?;
    if !clients
        .iter()
        .any(|candidate| candidate.id == client && candidate.detected)
    {
        return Err(format!(
            "Agent client is not installed or detected: {client}"
        ));
    }
    Ok(())
}

pub(crate) fn validate_mcp_clients<'a>(
    clients: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    for client in clients {
        validate_mcp_client(client)?;
    }
    Ok(())
}

pub(crate) fn validate_skill_client(client: &str) -> Result<(), String> {
    if !client_supports_skills(client) {
        return Err(format!(
            "Skill synchronization is not supported for {client}"
        ));
    }
    let clients = detect_agent_tool_clients()?;
    if !clients
        .iter()
        .any(|candidate| candidate.id == client && candidate.detected)
    {
        return Err(format!(
            "Agent client is not installed or detected: {client}"
        ));
    }
    Ok(())
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create directory {}: {error}", parent.display()))?;
    }
    Ok(())
}

fn read_json_value(path: &Path) -> Result<Value, String> {
    let raw = read_optional_text(path)?;
    let content = raw.trim_start_matches('\u{feff}');
    if content.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&content)
        .or_else(|_| json5::from_str(&content))
        .map_err(|_| format!("Corrupt JSON configuration {}", path.display()))
}

fn write_json_value(path: &Path, value: &Value) -> Result<(), String> {
    ensure_parent(path)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    write_config(path, &bytes)
}

fn read_optional_text(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => {
            observe(path, Some(text.as_bytes()));
            Ok(text)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            observe(path, None);
            Ok(String::new())
        }
        Err(error) => Err(format!("Failed to read {}: {error}", path.display())),
    }
}

fn ensure_object<'a>(
    root: &'a mut Map<String, Value>,
    key: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    root.entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            format!("Expected an object at {key}. Existing configuration was preserved.")
        })
}

fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        match value {
                            Value::String(text) => text.clone(),
                            Value::Null => String::new(),
                            other => other.to_string(),
                        },
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn normalize_transport(value: Option<&str>) -> String {
    match value
        .unwrap_or("stdio")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "local" => "stdio".into(),
        "remote" | "streamable-http" | "http" => "http".into(),
        "sse" => "sse".into(),
        _ => "stdio".into(),
    }
}

fn mcp_server_from_value(client: &str, name: &str, value: &Value) -> Option<McpServer> {
    let object = value.as_object()?;
    let explicit_transport = object
        .get("type")
        .or_else(|| object.get("transport"))
        .and_then(Value::as_str);
    let raw_command = object.get("command");
    let has_command = match raw_command {
        Some(Value::Array(parts)) => parts
            .first()
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty()),
        Some(Value::String(command)) => !command.trim().is_empty(),
        _ => false,
    };
    let endpoint = match client {
        "antigravity-cli" => object.get("serverUrl").or_else(|| object.get("url")),
        "gemini-cli" => object.get("httpUrl").or_else(|| object.get("url")),
        _ => object.get("url"),
    }
    .and_then(Value::as_str);
    let has_url = endpoint.is_some_and(|url| !url.trim().is_empty());
    let transport = match explicit_transport {
        _ if client == "gemini-cli" && !has_command && has_url => {
            if object.contains_key("httpUrl") {
                "http".to_string()
            } else {
                "sse".to_string()
            }
        }
        Some(raw) => normalize_transport(Some(raw)),
        None if !has_command && has_url => "http".to_string(),
        None => "stdio".to_string(),
    };
    let (command, args) = match raw_command {
        Some(Value::Array(parts)) => (
            parts.first().and_then(Value::as_str).map(str::to_string),
            parts
                .iter()
                .skip(1)
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        ),
        Some(Value::String(command)) => (
            Some(command.clone()),
            object
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        _ => (None, Vec::new()),
    };
    let enabled = if client == "antigravity-cli" {
        !object
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    } else {
        object
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    };
    let server = McpServer {
        id: String::new(),
        name: name.to_string(),
        transport,
        command,
        args,
        env: string_map(object.get("env").or_else(|| object.get("environment"))),
        url: endpoint.map(str::to_string),
        headers: string_map(object.get("headers").or_else(|| object.get("http_headers"))),
        enabled,
        description: object
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        clients: BTreeMap::from([(client.to_string(), enabled)]),
        client_names: BTreeMap::new(),
    };
    match server.transport.as_str() {
        "stdio"
            if server
                .command
                .as_deref()
                .is_some_and(|command| !command.trim().is_empty()) =>
        {
            Some(server)
        }
        "http" | "sse"
            if server
                .url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty()) =>
        {
            Some(server)
        }
        _ => None,
    }
}

fn mcp_key(server: &McpServer) -> String {
    let transport = normalize_transport(Some(&server.transport));
    let payload = match transport.as_str() {
        "http" | "sse" => json!({
            "transport": transport,
            "url": server.url.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            "headers": server.headers,
        }),
        _ => json!({
            "transport": "stdio",
            "command": server.command.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            "args": server.args,
            "env": server.env,
        }),
    };
    sha256_bytes(serde_json::to_vec(&payload).unwrap_or_default().as_slice())
}

fn parse_mcp_file(client: &str, path: &Path) -> Result<Vec<McpServer>, String> {
    let root = if client == "codex" {
        let content = read_optional_text(path)?;
        let value: toml::Value = toml::from_str(content.trim_start_matches('\u{feff}'))
            .map_err(|_| "Corrupt Codex config.toml. Check the TOML syntax.")?;
        serde_json::to_value(value).map_err(|error| error.to_string())?
    } else {
        read_json_value(path)?
    };
    let servers = match client {
        "codex" => root.get("mcp_servers"),
        "opencode" => root.get("mcp"),
        "openclaw" | "zcode" => root.get("mcp").and_then(|value| value.get("servers")),
        _ => root.get("mcpServers"),
    };
    if !root.is_object()
        || (matches!(client, "zcode" | "openclaw" | "gemini-cli")
            && root.get("mcp").is_some_and(|v| !v.is_object()))
    {
        return Err(format!("Invalid {client} MCP configuration structure"));
    }
    let Some(servers) = servers else {
        return Ok(Vec::new());
    };
    let servers = servers
        .as_object()
        .ok_or_else(|| format!("Invalid {client} MCP server map"))?;
    let mut parsed = Vec::new();
    for (name, value) in servers {
        let Some(mut server) = mcp_server_from_value(client, name, value) else {
            // An unsupported entry must never be mistaken for a deleted server.
            return Err(format!(
                "Unsupported or incomplete MCP entry in {client}: {name}"
            ));
        };
        if client == "gemini-cli" {
            server.enabled = !gemini_excluded(&root, name)? && gemini_allowed(&root, name)?;
            server.clients.insert(client.to_owned(), server.enabled);
        }
        parsed.push(server);
    }
    Ok(parsed)
}

pub(crate) fn detect_agent_tools_with_cache(
    hash_cache: &mut HashMap<String, String>,
) -> Result<AgentToolDetection, String> {
    let clients = detect_agent_tool_clients()?;
    let mut mcp_servers = Vec::new();
    let mut skills = Vec::new();
    let mut errors = Vec::new();
    for client in &clients {
        if client.mcp_supported {
            for config_path in &client.config_paths {
                let path = PathBuf::from(config_path);
                if !path.is_file() {
                    continue;
                }
                match parse_mcp_file(&client.id, &path) {
                    Ok(servers) => {
                        for server in servers {
                            mcp_servers.push(DetectedMcpServer {
                                key: mcp_key(&server),
                                client: client.id.clone(),
                                config_path: config_path.clone(),
                                server,
                            });
                        }
                    }
                    Err(error) => errors.push(format!("{}: {error}", path.display())),
                }
            }
        }
        if client.skill_supported {
            let home = home_directory().ok_or("Failed to resolve home directory")?;
            let mut seen = HashSet::new();
            for root in client_skill_roots(&home, &client.id) {
                if !root.is_dir() {
                    continue;
                }
                let canonical = fs::canonicalize(&root)
                    .map_err(|error| format!("Failed to resolve {}: {error}", root.display()))?;
                if !seen.insert(canonical.clone()) {
                    continue;
                }
                let mut entries = Vec::new();
                scan_root(&canonical, "project", &mut entries, 500);
                for entry in entries {
                    let Some(hash) = skill_tree_hash_cached(&entry.path, hash_cache)
                        .or_else(|| skill_content_hash(&entry.path))
                    else {
                        continue;
                    };
                    let enabled = match agent_skill_enabled(
                        &client.id,
                        &entry.path,
                        &entry.name,
                        &entry.id,
                    ) {
                        Ok(value) => value,
                        Err(error) => {
                            errors.push(format!("{}: {error}", client.name));
                            break;
                        }
                    };
                    skills.push(DetectedSkill {
                        key: hash.clone(),
                        client: client.id.clone(),
                        name: entry.name,
                        path: entry.path,
                        description: entry.description,
                        enabled,
                        hash,
                    });
                }
            }
        }
    }
    mcp_servers.sort_by(|left, right| {
        left.server
            .name
            .cmp(&right.server.name)
            .then(left.client.cmp(&right.client))
    });
    skills.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.client.cmp(&right.client))
    });
    Ok(AgentToolDetection {
        clients,
        mcp_servers,
        skills,
        errors,
    })
}

pub(crate) fn detect_agent_tools() -> Result<AgentToolDetection, String> {
    let mut hash_cache = HashMap::new();
    detect_agent_tools_with_cache(&mut hash_cache)
}

fn read_mcp_server_from_client_at_home(
    home: &Path,
    client: &str,
    name: &str,
) -> Result<Option<McpServer>, String> {
    let path = client_config_path(home, client)?;
    if !path.is_file() {
        return Ok(None);
    }
    Ok(parse_mcp_file(client, &path)?
        .into_iter()
        .find(|server| server.name == name))
}

fn read_mcp_server_from_client(client: &str, name: &str) -> Result<Option<McpServer>, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    read_mcp_server_from_client_at_home(&home, client, name)
}

fn skill_selector_name(file: &Path, fallback: &str) -> String {
    fs::read_to_string(file)
        .ok()
        .and_then(|body| crate::agent_skills::parse_frontmatter(&body).0)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fallback.to_owned())
}

fn agent_skill_enabled_at_home(
    home: &Path,
    client: &str,
    skill_path: &str,
    skill_name: &str,
    skill_id: &str,
) -> Result<bool, String> {
    match client {
        "codex" => {
            let path = ecpa_agents::codex_configuration_directory(home).join("config.toml");
            if !path.is_file() {
                return Ok(true);
            }
            let document = skill_config(&path, true)?;
            let mut enabled = true;
            if let Some(configs) = document
                .get("skills")
                .and_then(|value| value.get("config"))
                .and_then(Value::as_array)
            {
                for config in configs {
                    let path_matches =
                        config
                            .get("path")
                            .and_then(Value::as_str)
                            .is_some_and(|value| {
                                same_skill_path(Path::new(value), Path::new(skill_path))
                            });
                    let name_matches = config
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|value| value == skill_name);
                    if path_matches || name_matches {
                        enabled = config
                            .get("enabled")
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                    }
                }
            }
            Ok(enabled)
        }
        "openclaw" => {
            let path = client_config_path(home, client)?;
            if !path.is_file() {
                return Ok(true);
            }
            let root = skill_config(&path, false)?;
            Ok(root
                .get("skills")
                .and_then(|value| value.get("entries"))
                .and_then(|value| value.get(skill_id))
                .and_then(|value| value.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true))
        }
        _ => Ok(true),
    }
}

fn agent_skill_enabled(
    client: &str,
    skill_path: &str,
    skill_name: &str,
    skill_id: &str,
) -> Result<bool, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    agent_skill_enabled_at_home(&home, client, skill_path, skill_name, skill_id)
}

fn unique_server_name(base: &str, client: &str, servers: &[McpServer]) -> String {
    let has_name = |name: &str| {
        servers
            .iter()
            .any(|server| server.name.eq_ignore_ascii_case(name))
    };
    if !has_name(base) {
        return base.to_string();
    }
    let with_client = format!("{base} ({client})");
    if !has_name(&with_client) {
        return with_client;
    }
    deduplicate_with(&with_client, has_name)
}

fn mcp_client_state(
    home: &Path,
    client: &str,
    name: &str,
) -> Result<(Option<McpServer>, String, bool), String> {
    let found = read_mcp_server_from_client_at_home(home, client, name)?;
    let hash = found
        .as_ref()
        .map(mcp_key)
        .unwrap_or_else(|| ABSENT_HASH.to_string());
    let enabled = found.as_ref().map(|server| server.enabled).unwrap_or(false);
    Ok((found, hash, enabled))
}

fn mcp_client_state_cached(
    home: &Path,
    client: &str,
    name: &str,
    cache: &mut HashMap<String, Result<Vec<McpServer>, String>>,
    reported_errors: &mut HashSet<String>,
    errors: &mut Vec<String>,
) -> Option<(Option<McpServer>, String, bool)> {
    if !cache.contains_key(client) {
        let parsed = client_config_path(home, client).and_then(|path| {
            if !path.is_file() {
                Ok(Vec::new())
            } else {
                parse_mcp_file(client, &path)
            }
        });
        cache.insert(client.to_string(), parsed);
    }
    match cache.get(client)? {
        Ok(servers) => {
            let found = servers.iter().find(|server| server.name == name).cloned();
            let hash = found
                .as_ref()
                .map(mcp_key)
                .unwrap_or_else(|| ABSENT_HASH.to_string());
            let enabled = found.as_ref().map(|server| server.enabled).unwrap_or(false);
            Some((found, hash, enabled))
        }
        Err(error) => {
            if reported_errors.insert(client.to_string()) {
                errors.push(format!("{client}: {error}"));
            }
            None
        }
    }
}

fn record_mcp_snapshot(
    state: &mut AgentToolSyncState,
    server_id: &str,
    client: &str,
    server: &McpServer,
    effective_enabled: bool,
) {
    let center_hash = mcp_key(server);
    let (agent_hash, agent_enabled) =
        if !effective_enabled && !client_has_native_mcp_enabled(client) {
            (ABSENT_HASH.to_string(), false)
        } else {
            (center_hash.clone(), effective_enabled)
        };
    state.mcp.entry(server_id.to_string()).or_default().insert(
        client.to_string(),
        AgentToolSyncSnapshot {
            agent_hash,
            center_hash,
            agent_enabled,
            center_enabled: effective_enabled,
        },
    );
}

fn record_absent_mcp(state: &mut AgentToolSyncState, server: &McpServer, client: &str) {
    state.mcp.entry(server.id.clone()).or_default().insert(
        client.to_owned(),
        AgentToolSyncSnapshot {
            agent_hash: ABSENT_HASH.to_owned(),
            center_hash: mcp_key(server),
            agent_enabled: false,
            center_enabled: false,
        },
    );
}

fn remove_mcp_snapshot(state: &mut AgentToolSyncState, server_id: &str, client: &str) {
    if let Some(clients) = state.mcp.get_mut(server_id) {
        clients.remove(client);
        if clients.is_empty() {
            state.mcp.remove(server_id);
        }
    }
}

fn apply_mcp_config_from_agent(center: &mut McpServer, agent: &McpServer) {
    center.transport = agent.transport.clone();
    center.command = agent.command.clone();
    center.args = agent.args.clone();
    center.env = agent.env.clone();
    center.url = agent.url.clone();
    center.headers = agent.headers.clone();
}

fn set_client_enabled_preserving_others(
    global_enabled: &mut bool,
    clients: &mut BTreeMap<String, bool>,
    target_client: &str,
    new_enabled: bool,
) {
    if new_enabled && !*global_enabled {
        for (other, value) in clients.iter_mut() {
            if other != target_client {
                *value = false;
            }
        }
        *global_enabled = true;
    }
    clients.insert(target_client.to_string(), new_enabled);
}

fn conflict_revision(
    agent: &str,
    center: &str,
    agent_enabled: bool,
    center_enabled: bool,
) -> String {
    sha256_bytes(format!("{agent}/{center}/{agent_enabled}/{center_enabled}").as_bytes())
}

fn check_revision(expected: &str, actual: String) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err("冲突内容已再次变化，已停止写入。请核对刷新后的两个版本。".into())
    }
}

fn mcp_conflict_item(
    server: &McpServer,
    client: &str,
    agent_hash: &str,
    agent_enabled: bool,
    center_enabled: bool,
    reason: &str,
) -> AgentToolSyncConflict {
    let label = display_client_name(client);
    let agent_summary = if agent_hash == ABSENT_HASH {
        "智能体侧已移除".to_string()
    } else if agent_enabled {
        "智能体侧已启用（内容或状态有改动）".to_string()
    } else {
        "智能体侧已停用".to_string()
    };
    let center_summary = if center_enabled {
        "ECPA 侧已启用".to_string()
    } else {
        "ECPA 侧已停用".to_string()
    };
    AgentToolSyncConflict {
        kind: "mcp".into(),
        revision: conflict_revision(agent_hash, &mcp_key(server), agent_enabled, center_enabled),
        id: server.id.clone(),
        name: server.name.clone(),
        client: client.to_string(),
        client_name: label.clone(),
        message: format!("MCP「{}」在 {} 存在冲突：{}", server.name, label, reason),
        agent_summary,
        center_summary,
    }
}

fn skill_conflict_item(
    skill_path: &Path,
    skill_name: &str,
    client: &str,
    agent_hash: &str,
    center_hash: &str,
    agent_enabled: bool,
    center_enabled: bool,
    reason: &str,
) -> AgentToolSyncConflict {
    let label = display_client_name(client);
    let agent_summary = if agent_hash == ABSENT_HASH {
        "智能体侧已移除".to_string()
    } else if agent_enabled {
        "智能体侧已启用（文件或状态有改动）".to_string()
    } else {
        "智能体侧已停用".to_string()
    };
    let center_summary = if center_enabled {
        "ECPA 侧已启用".to_string()
    } else {
        "ECPA 侧已停用".to_string()
    };
    AgentToolSyncConflict {
        kind: "skill".into(),
        revision: conflict_revision(agent_hash, center_hash, agent_enabled, center_enabled),
        id: skill_path.to_string_lossy().into_owned(),
        name: skill_name.to_string(),
        client: client.to_string(),
        client_name: label.clone(),
        message: format!("Skill「{}」在 {} 存在冲突：{}", skill_name, label, reason),
        agent_summary,
        center_summary,
    }
}

fn preflight_mcp_client_write_at_home(
    home: &Path,
    server: &McpServer,
    client: &str,
    target_enabled: bool,
    sync_state: &AgentToolSyncState,
) -> Result<(), String> {
    if server.transport == "sse" && matches!(client, "codex" | "antigravity-cli") {
        return Err(format!(
            "{} requires Streamable HTTP or stdio",
            display_client_name(client)
        ));
    }
    let (agent_server, agent_hash, agent_enabled) =
        mcp_client_state(home, client, server.agent_name(client))?;
    let center_hash = mcp_key(server);
    let (desired_agent_hash, desired_agent_enabled) =
        if !target_enabled && !client_has_native_mcp_enabled(client) {
            (ABSENT_HASH.to_string(), false)
        } else {
            (center_hash.clone(), target_enabled)
        };
    if agent_hash == desired_agent_hash && agent_enabled == desired_agent_enabled {
        return Ok(());
    }
    let snapshot = sync_state
        .mcp
        .get(&server.id)
        .and_then(|clients| clients.get(client));
    match snapshot {
        Some(snapshot) => {
            if agent_hash != snapshot.agent_hash || agent_enabled != snapshot.agent_enabled {
                return Err(format!(
                    "MCP「{}」在 {} 存在外部修改，已阻止覆盖。请先点击「探测并同步」或在冲突项中选择保留哪一侧。",
                    server.name,
                    display_client_name(client)
                ));
            }
        }
        None => {
            if agent_server.is_some() {
                return Err(format!(
                    "MCP「{}」在 {} 已存在不同配置且无同步快照，已阻止覆盖。请先点击「探测并同步」或手动解决冲突。",
                    server.name,
                    display_client_name(client)
                ));
            }
        }
    }
    Ok(())
}

fn preflight_mcp_client_removal_at_home(
    home: &Path,
    server: &McpServer,
    client: &str,
    sync_state: &AgentToolSyncState,
) -> Result<(), String> {
    let (agent_server, agent_hash, agent_enabled) =
        mcp_client_state(home, client, server.agent_name(client))?;
    if agent_server.is_none() {
        return Ok(());
    }
    let snapshot = sync_state
        .mcp
        .get(&server.id)
        .and_then(|clients| clients.get(client));
    match snapshot {
        Some(snapshot) => {
            if agent_hash != snapshot.agent_hash || agent_enabled != snapshot.agent_enabled {
                return Err(format!(
                    "MCP「{}」在 {} 存在外部修改，已阻止移除。请先点击「探测并同步」解决冲突。",
                    server.name,
                    display_client_name(client)
                ));
            }
        }
        None => {
            let center_hash = mcp_key(server);
            if agent_hash != center_hash {
                return Err(format!(
                    "MCP「{}」在 {} 与 ECPA 配置不一致且无同步快照，已阻止移除。",
                    server.name,
                    display_client_name(client)
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn save_mcp_server_with_sync(
    path: &Path,
    server: McpServer,
) -> Result<McpServer, String> {
    let mut normalized = normalize_server(server);
    normalized.client_names.clear();
    validate_mcp_clients(normalized.clients.keys().map(String::as_str))?;
    let mut servers = read_servers_from_path(path)?;
    if normalized.id.is_empty() {
        normalized.id = deduplicate_with(&generate_slug(&normalized.name), |candidate| {
            servers.iter().any(|existing| existing.id == candidate)
        });
    }
    validate_server_for_save(&servers, &normalized)?;
    let previous = servers
        .iter()
        .find(|existing| existing.id == normalized.id)
        .cloned();
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut sync_state = load_agent_tool_sync_state()?;
    let mut absent = HashSet::new();

    if let Some(ref prev) = previous {
        normalized.client_names = prev.client_names.clone();
        normalized
            .client_names
            .retain(|id, _| normalized.clients.contains_key(id));
        for client in prev.clients.keys() {
            let removed = !normalized.clients.contains_key(client);
            let renamed = prev.agent_name(client) != normalized.agent_name(client);
            if removed || renamed {
                validate_mcp_client(client)?;
                preflight_mcp_client_removal_at_home(&home, prev, client, &sync_state)?;
            }
        }
    }
    for (client, client_enabled) in &normalized.clients {
        let effective = normalized.enabled && *client_enabled;
        if previous
            .as_ref()
            .is_some_and(|prev| prev.agent_name(client) != normalized.agent_name(client))
        {
            if mcp_client_state(&home, client, normalized.agent_name(client))?
                .0
                .is_some()
            {
                return Err(format!(
                    "MCP name already exists in {}",
                    display_client_name(client)
                ));
            }
        } else {
            preflight_mcp_client_write_at_home(&home, &normalized, client, effective, &sync_state)?;
        }
    }

    for (client, client_enabled) in &normalized.clients {
        let effective = normalized.enabled && *client_enabled;
        if !effective
            && mcp_client_state(&home, client, normalized.agent_name(client))?
                .0
                .is_none()
        {
            absent.insert(client.clone());
            continue;
        }
        sync_mcp_server_for_client_at_home(&home, &normalized, client, effective)?;
    }
    if let Some(ref prev) = previous {
        for client in prev.clients.keys() {
            let removed = !normalized.clients.contains_key(client);
            let renamed = prev.agent_name(client) != normalized.agent_name(client);
            if removed || renamed {
                remove_mcp_server_from_client_at_home(&home, prev, client)?;
                if removed {
                    remove_mcp_snapshot(&mut sync_state, &prev.id, client);
                }
            }
        }
    }
    if let Some(pos) = servers
        .iter()
        .position(|existing| existing.id == normalized.id)
    {
        servers[pos] = normalized.clone();
    } else {
        servers.push(normalized.clone());
    }
    write_servers_to_path(path, &servers)?;
    for (client, client_enabled) in &normalized.clients {
        let effective = normalized.enabled && *client_enabled;
        if absent.contains(client) {
            record_absent_mcp(&mut sync_state, &normalized, client);
            continue;
        }
        record_mcp_snapshot(
            &mut sync_state,
            &normalized.id,
            client,
            &normalized,
            effective,
        );
    }
    write_agent_tool_sync_state(&sync_state)?;
    Ok(normalized)
}

pub(crate) fn delete_mcp_server_with_sync(path: &Path, id: &str) -> Result<(), String> {
    let mut servers = read_servers_from_path(path)?;
    let pos = servers
        .iter()
        .position(|existing| existing.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    let server = servers[pos].clone();
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut sync_state = load_agent_tool_sync_state()?;
    validate_mcp_clients(server.clients.keys().map(String::as_str))?;
    for client in server.clients.keys() {
        preflight_mcp_client_removal_at_home(&home, &server, client, &sync_state)?;
    }
    for client in server.clients.keys() {
        remove_mcp_server_from_client_at_home(&home, &server, client)?;
        remove_mcp_snapshot(&mut sync_state, &server.id, client);
    }
    servers.remove(pos);
    write_servers_to_path(path, &servers)?;
    write_agent_tool_sync_state(&sync_state)?;
    Ok(())
}

pub(crate) fn set_mcp_server_enabled_with_sync(
    path: &Path,
    id: &str,
    enabled: bool,
) -> Result<McpServer, String> {
    let mut updated = read_servers_from_path(path)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    updated.enabled = enabled;
    save_mcp_server_with_sync(path, updated)
}

pub(crate) fn set_mcp_server_client_enabled_with_sync(
    path: &Path,
    id: &str,
    client: &str,
    enabled: bool,
) -> Result<McpServer, String> {
    validate_mcp_client(client)?;
    let mut servers = read_servers_from_path(path)?;
    let pos = servers
        .iter()
        .position(|existing| existing.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    let mut updated = servers[pos].clone();
    set_client_enabled_preserving_others(
        &mut updated.enabled,
        &mut updated.clients,
        client,
        enabled,
    );
    let effective = updated.enabled && enabled;
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut sync_state = load_agent_tool_sync_state()?;
    preflight_mcp_client_write_at_home(&home, &updated, client, effective, &sync_state)?;
    if !effective
        && mcp_client_state(&home, client, updated.agent_name(client))?
            .0
            .is_none()
    {
        record_absent_mcp(&mut sync_state, &updated, client);
    } else {
        sync_mcp_server_for_client_at_home(&home, &updated, client, effective)?;
        record_mcp_snapshot(&mut sync_state, &updated.id, client, &updated, effective);
    }
    servers[pos] = updated.clone();
    write_servers_to_path(path, &servers)?;
    write_agent_tool_sync_state(&sync_state)?;
    Ok(updated)
}

fn resolve_mcp_conflict_at_home(
    home: &Path,
    servers_path: &Path,
    sync_state: &mut AgentToolSyncState,
    id: &str,
    client: &str,
    source: &str,
) -> Result<McpServer, String> {
    let mut servers = read_servers_from_path(servers_path)?;
    let pos = servers
        .iter()
        .position(|existing| existing.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    let mut server = servers[pos].clone();
    if !server.clients.contains_key(client) {
        return Err("Unknown MCP binding".into());
    }
    match source {
        "center" => {
            let client_enabled = server.clients.get(client).copied().unwrap_or(true);
            let effective = server.enabled && client_enabled;
            server.clients.insert(client.to_string(), client_enabled);
            sync_mcp_server_for_client_at_home(home, &server, client, effective)?;
            record_mcp_snapshot(sync_state, &server.id, client, &server, effective);
        }
        "agent" => {
            let (agent_server, _, agent_enabled) =
                mcp_client_state(home, client, server.agent_name(client))?;
            if let Some(agent_server) = agent_server {
                apply_mcp_config_from_agent(&mut server, &agent_server);
                set_client_enabled_preserving_others(
                    &mut server.enabled,
                    &mut server.clients,
                    client,
                    agent_enabled,
                );
                let effective = server.enabled && agent_enabled;
                record_mcp_snapshot(sync_state, &server.id, client, &server, effective);
            } else {
                server.clients.insert(client.to_string(), false);
                sync_state.mcp.entry(server.id.clone()).or_default().insert(
                    client.to_string(),
                    AgentToolSyncSnapshot {
                        agent_hash: ABSENT_HASH.to_string(),
                        center_hash: mcp_key(&server),
                        agent_enabled: false,
                        center_enabled: false,
                    },
                );
            }
        }
        other => return Err(format!("Unsupported conflict resolution source: {other}")),
    }
    servers[pos] = server.clone();
    write_servers_to_path(servers_path, &servers)?;
    Ok(server)
}

pub(crate) fn resolve_mcp_conflict_with_sync(
    path: &Path,
    id: &str,
    client: &str,
    source: &str,
    revision: &str,
) -> Result<McpServer, String> {
    validate_mcp_client(client)?;
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut sync_state = load_agent_tool_sync_state()?;
    let server = read_servers_from_path(path)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or("MCP server no longer exists")?;
    let (_, hash, enabled) = mcp_client_state(&home, client, server.agent_name(client))?;
    check_revision(
        revision,
        conflict_revision(
            &hash,
            &mcp_key(&server),
            enabled,
            server.enabled && server.clients.get(client) == Some(&true),
        ),
    )?;
    let updated = resolve_mcp_conflict_at_home(&home, path, &mut sync_state, id, client, source)?;
    write_agent_tool_sync_state(&sync_state)?;
    Ok(updated)
}

struct PendingMcpClientSync {
    client: String,
    action: SyncAction,
    agent_server: Option<McpServer>,
    agent_hash: String,
    agent_enabled: bool,
    center_enabled: bool,
}

fn sync_mcp_servers_at_home(
    home: &Path,
    detected_clients: &[AgentToolClient],
    detected_mcp_servers: Vec<DetectedMcpServer>,
    failed_mcp_clients: &HashSet<String>,
    servers: &mut Vec<McpServer>,
    sync_state: &mut AgentToolSyncState,
    result: &mut AgentToolImportResult,
    dry_run: bool,
) {
    let detected_ids: HashSet<&str> = detected_clients
        .iter()
        .filter(|client| client.mcp_supported)
        .map(|client| client.id.as_str())
        .collect();
    let mut managed_keys: HashSet<(String, String)> = HashSet::new();
    let mut mcp_cache: HashMap<String, Result<Vec<McpServer>, String>> = HashMap::new();
    let mut reported_mcp_errors: HashSet<String> = HashSet::new();

    for server in servers.iter_mut() {
        let client_entries: Vec<(String, bool)> = server
            .clients
            .iter()
            .map(|(client, enabled)| (client.clone(), *enabled))
            .collect();
        let center_hash = mcp_key(server);
        let mut pending: Vec<PendingMcpClientSync> = Vec::new();
        for (client, client_enabled) in client_entries {
            managed_keys.insert((client.clone(), server.agent_name(&client).to_owned()));
            if !detected_ids.contains(client.as_str()) || failed_mcp_clients.contains(&client) {
                continue;
            }
            let Some((agent_server, agent_hash, agent_enabled)) = mcp_client_state_cached(
                home,
                &client,
                server.agent_name(&client),
                &mut mcp_cache,
                &mut reported_mcp_errors,
                &mut result.errors,
            ) else {
                continue;
            };
            let center_enabled = server.enabled && client_enabled;
            let snapshot = sync_state
                .mcp
                .get(&server.id)
                .and_then(|clients| clients.get(&client));
            let action = sync_action(
                &agent_hash,
                &center_hash,
                agent_enabled,
                center_enabled,
                snapshot,
            );
            let action = if action == SyncAction::Conflict
                && snapshot.is_none()
                && !center_enabled
                && agent_server.is_none()
            {
                SyncAction::Converged
            } else {
                action
            };
            pending.push(PendingMcpClientSync {
                client,
                action,
                agent_server,
                agent_hash,
                agent_enabled,
                center_enabled,
            });
        }

        let content_imports: Vec<(String, String)> = pending
            .iter()
            .filter(|item| item.action == SyncAction::ImportToCenter)
            .filter_map(|item| {
                let agent_server = item.agent_server.as_ref()?;
                let hash = mcp_key(agent_server);
                (hash != center_hash).then_some((item.client.clone(), hash))
            })
            .collect();
        let distinct_import_hashes: HashSet<&str> = content_imports
            .iter()
            .map(|(_, hash)| hash.as_str())
            .collect();
        let multi_client_content_conflict = distinct_import_hashes.len() > 1;
        let has_content_conflict = multi_client_content_conflict
            || pending.iter().any(|item| {
                item.action == SyncAction::Conflict
                    && item.agent_hash != ABSENT_HASH
                    && item.agent_hash != center_hash
            });

        let mut imported_content = false;
        let has_content_import = !distinct_import_hashes.is_empty();
        if !dry_run && !has_content_conflict && distinct_import_hashes.len() == 1 {
            if let Some(source) = pending
                .iter()
                .find(|item| {
                    item.action == SyncAction::ImportToCenter
                        && item
                            .agent_server
                            .as_ref()
                            .is_some_and(|srv| mcp_key(srv) != center_hash)
                })
                .and_then(|item| item.agent_server.as_ref())
            {
                apply_mcp_config_from_agent(server, source);
                imported_content = true;
            }
        }
        let updated_center_hash = mcp_key(server);

        for item in pending {
            let is_content_import = item.action == SyncAction::ImportToCenter
                && item
                    .agent_server
                    .as_ref()
                    .is_some_and(|srv| mcp_key(srv) != center_hash);
            if has_content_conflict && is_content_import {
                let reason = if multi_client_content_conflict {
                    "多个智能体同时修改了同一 MCP 且内容不同，已保留各方内容。"
                } else {
                    "同一 MCP 的其他智能体存在内容冲突，已暂缓拉取并保留各方内容。"
                };
                let conflict = mcp_conflict_item(
                    server,
                    &item.client,
                    &item.agent_hash,
                    item.agent_enabled,
                    item.center_enabled,
                    reason,
                );
                result.conflicts.push(conflict.message.clone());
                result.conflict_items.push(conflict);
                continue;
            }
            if !dry_run && has_content_import && !imported_content && is_content_import {
                continue;
            }

            // A removed local key stays removed when another agent edits the shared definition.
            // Only an explicit re-enable may recreate it.
            if item.agent_server.is_none()
                && !item.center_enabled
                && matches!(
                    item.action,
                    SyncAction::None | SyncAction::PushToAgent | SyncAction::Converged
                )
            {
                if !dry_run {
                    record_absent_mcp(sync_state, server, &item.client);
                }
                continue;
            }
            match item.action {
                SyncAction::None | SyncAction::Converged if imported_content => {
                    if !dry_run {
                        let effective = server.enabled
                            && server.clients.get(&item.client).copied().unwrap_or(false);
                        match sync_mcp_server_for_client_at_home(
                            home,
                            server,
                            &item.client,
                            effective,
                        ) {
                            Ok(()) => {
                                mcp_cache.remove(&item.client);
                                record_mcp_snapshot(
                                    sync_state,
                                    &server.id,
                                    &item.client,
                                    server,
                                    effective,
                                );
                                result.pushed += 1;
                                result.updated += 1;
                            }
                            Err(error) => {
                                result
                                    .errors
                                    .push(format!("{} ({}): {error}", item.client, server.name));
                            }
                        }
                    }
                }
                SyncAction::None => {}
                SyncAction::Converged => {
                    if !dry_run {
                        record_mcp_snapshot(
                            sync_state,
                            &server.id,
                            &item.client,
                            server,
                            item.center_enabled,
                        );
                    }
                }
                SyncAction::ImportToCenter => {
                    if !dry_run {
                        if item.agent_server.is_some() {
                            set_client_enabled_preserving_others(
                                &mut server.enabled,
                                &mut server.clients,
                                &item.client,
                                item.agent_enabled,
                            );
                            let effective = server.enabled && item.agent_enabled;
                            // One agent edited the definition while another only toggled it.
                            // Keep both changes and never snapshot content that was not written.
                            if imported_content && item.agent_hash != updated_center_hash {
                                if let Err(err) = sync_mcp_server_for_client_at_home(
                                    home,
                                    server,
                                    &item.client,
                                    effective,
                                ) {
                                    result
                                        .errors
                                        .push(format!("{} ({}): {err}", item.client, server.name));
                                    continue;
                                }
                                mcp_cache.remove(&item.client);
                                result.pushed += 1;
                            }
                            record_mcp_snapshot(
                                sync_state,
                                &server.id,
                                &item.client,
                                server,
                                effective,
                            );
                        } else {
                            server.clients.insert(item.client.clone(), false);
                            sync_state.mcp.entry(server.id.clone()).or_default().insert(
                                item.client.clone(),
                                AgentToolSyncSnapshot {
                                    agent_hash: ABSENT_HASH.to_string(),
                                    center_hash: updated_center_hash.clone(),
                                    agent_enabled: false,
                                    center_enabled: false,
                                },
                            );
                        }
                        result.pulled += 1;
                        result.updated += 1;
                    }
                }
                SyncAction::PushToAgent => {
                    if !dry_run {
                        let effective = server.enabled
                            && server.clients.get(&item.client).copied().unwrap_or(false);
                        match sync_mcp_server_for_client_at_home(
                            home,
                            server,
                            &item.client,
                            effective,
                        ) {
                            Ok(()) => {
                                mcp_cache.remove(&item.client);
                                record_mcp_snapshot(
                                    sync_state,
                                    &server.id,
                                    &item.client,
                                    server,
                                    effective,
                                );
                                result.pushed += 1;
                                result.updated += 1;
                            }
                            Err(error) => {
                                result
                                    .errors
                                    .push(format!("{} ({}): {error}", item.client, server.name));
                            }
                        }
                    }
                }
                SyncAction::Conflict => {
                    let has_snapshot = sync_state
                        .mcp
                        .get(&server.id)
                        .and_then(|clients| clients.get(&item.client))
                        .is_some();
                    let reason = if has_snapshot {
                        "ECPA 与智能体侧同时发生改动且结果不同，已保留双方。"
                    } else {
                        "无历史同步快照且两边配置不一致，已阻止自动覆盖。"
                    };
                    let conflict = mcp_conflict_item(
                        server,
                        &item.client,
                        &item.agent_hash,
                        item.agent_enabled,
                        item.center_enabled,
                        reason,
                    );
                    result.conflicts.push(conflict.message.clone());
                    result.conflict_items.push(conflict);
                }
            }
        }
    }

    if dry_run {
        return;
    }

    let mut by_key: HashMap<String, usize> = servers
        .iter()
        .enumerate()
        .map(|(index, server)| (mcp_key(server), index))
        .collect();
    for detected in detected_mcp_servers {
        let managed_key = (detected.client.clone(), detected.server.name.clone());
        if !detected_ids.contains(detected.client.as_str())
            || failed_mcp_clients.contains(&detected.client)
            || managed_keys.contains(&managed_key)
        {
            continue;
        }
        managed_keys.insert(managed_key);
        if let Some(&index) = by_key
            .get(&detected.key)
            .filter(|&&idx| !servers[idx].clients.contains_key(&detected.client))
        {
            let server = &mut servers[index];
            let agent_enabled = detected
                .server
                .clients
                .get(&detected.client)
                .copied()
                .unwrap_or(detected.server.enabled);
            if !server.clients.contains_key(&detected.client) {
                server.remember_name(&detected.client, &detected.server.name);
                set_client_enabled_preserving_others(
                    &mut server.enabled,
                    &mut server.clients,
                    &detected.client,
                    agent_enabled,
                );
                let effective = server.enabled && agent_enabled;
                record_mcp_snapshot(sync_state, &server.id, &detected.client, server, effective);
                result.updated += 1;
            }
        } else {
            let mut server = detected.server;
            let client_id = detected.client.clone();
            let agent_enabled = server
                .clients
                .get(&client_id)
                .copied()
                .unwrap_or(server.enabled);
            let local_name = server.name.clone();
            server.name = unique_server_name(&local_name, &client_id, servers);
            server.remember_name(&client_id, &local_name);
            // An agent's enable bit is a per-client preference, not a global veto.
            server.enabled = true;
            server.id = deduplicate_with(&generate_slug(&server.name), |id| {
                servers.iter().any(|existing| existing.id == *id)
            });
            if let Err(error) = validate_server_for_save(servers, &server) {
                result
                    .errors
                    .push(format!("{client_id} ({}): {error}", server.name));
                result.skipped += 1;
                continue;
            }
            record_mcp_snapshot(sync_state, &server.id, &client_id, &server, agent_enabled);
            by_key.insert(detected.key, servers.len());
            servers.push(server);
            result.added += 1;
        }
    }
}

struct SkillTargetInfo {
    target_dir: PathBuf,
    target_skill_file: PathBuf,
    root: PathBuf,
    is_in_place: bool,
    is_linked_root: bool,
    exists: bool,
    is_managed: bool,
    agent_hash: String,
    agent_enabled: bool,
}

fn inspect_skill_target_at_home(
    home: &Path,
    source_canonical: &Path,
    client: &str,
    known_center_hash: Option<&str>,
    hash_cache: &mut HashMap<String, String>,
) -> Result<SkillTargetInfo, String> {
    let source_dir = source_canonical
        .parent()
        .ok_or("Skill path has no parent directory")?;
    let dir_name = source_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("skill");
    let skill_id = crate::slugify(dir_name);
    let root = client_skills_path(home, client)
        .ok_or_else(|| format!("No skills directory found for {client}"))?;
    // A junction, a nested skill or a secondary search root can already expose the source.
    // Never flatten such a path into a new, unrelated top-level directory.
    let target_dir = if client_skill_roots(home, client)
        .into_iter()
        .filter_map(|candidate| fs::canonicalize(candidate).ok())
        .any(|candidate| source_dir != candidate && source_dir.starts_with(&candidate))
    {
        source_dir.to_path_buf()
    } else {
        root.join(
            source_dir
                .file_name()
                .ok_or("Missing skill directory name")?,
        )
    };
    let target_skill_file = target_dir.join("SKILL.md");
    let source_resolved = fs::canonicalize(source_dir).unwrap_or_else(|_| source_dir.to_path_buf());
    let target_resolved = fs::canonicalize(&target_dir).unwrap_or_else(|_| target_dir.clone());
    let is_in_place = source_resolved == target_resolved;
    let is_linked_root = is_linked_directory(&root) || is_linked_directory(&target_dir);
    let exists = target_dir.exists();
    let is_managed =
        fs::read(target_dir.join(".ecpa-managed")).is_ok_and(|v| v == b"managed-by-ecpa\n");
    if exists && (!target_skill_file.is_file() || is_linked_directory(&target_skill_file)) {
        return Err(format!(
            "Cannot synchronize incomplete or linked skill: {}",
            target_dir.display()
        ));
    }
    let agent_hash = if is_in_place {
        known_center_hash
            .map(str::to_string)
            .or_else(|| skill_tree_hash_cached(&source_canonical.to_string_lossy(), hash_cache))
            .or_else(|| skill_content_hash(&source_canonical.to_string_lossy()))
            .unwrap_or_else(|| ABSENT_HASH.to_string())
    } else if target_skill_file.is_file() {
        skill_tree_hash_cached(&target_skill_file.to_string_lossy(), hash_cache)
            .or_else(|| skill_content_hash(&target_skill_file.to_string_lossy()))
            .unwrap_or_else(|| ABSENT_HASH.to_string())
    } else {
        ABSENT_HASH.to_string()
    };
    let agent_enabled = if !exists {
        false
    } else if client_has_native_skill_enabled(client) {
        let lookup_path = if is_in_place {
            source_canonical
        } else {
            &target_skill_file
        };
        let name = skill_selector_name(lookup_path, dir_name);
        agent_skill_enabled_at_home(
            home,
            client,
            &lookup_path.to_string_lossy(),
            &name,
            &skill_id,
        )?
    } else {
        true
    };
    Ok(SkillTargetInfo {
        target_dir,
        target_skill_file,
        root,
        is_in_place,
        is_linked_root,
        exists,
        is_managed,
        agent_hash,
        agent_enabled,
    })
}

fn record_skill_snapshot(
    sync_state: &mut AgentToolSyncState,
    source_canonical: &Path,
    client: &str,
    center_hash: &str,
    center_enabled: bool,
    info: &SkillTargetInfo,
) {
    let (agent_hash, agent_enabled) = if !info.is_in_place && !center_enabled && !info.exists {
        (ABSENT_HASH.to_string(), false)
    } else {
        (info.agent_hash.clone(), info.agent_enabled)
    };
    set_skill_snapshot(
        sync_state,
        source_canonical,
        client,
        AgentToolSyncSnapshot {
            agent_hash,
            center_hash: center_hash.to_string(),
            agent_enabled,
            center_enabled,
        },
    );
}

fn preflight_skill_client_sync_at_home(
    home: &Path,
    source_canonical: &Path,
    client: &str,
    target_enabled: bool,
    sync_state: &AgentToolSyncState,
) -> Result<(), String> {
    if !client_supports_skills(client) {
        return Err(format!(
            "Skill synchronization is not supported for {client}"
        ));
    }
    let mut hash_cache = HashMap::new();
    let center_hash = skill_tree_hash_cached(&source_canonical.to_string_lossy(), &mut hash_cache)
        .or_else(|| skill_content_hash(&source_canonical.to_string_lossy()))
        .ok_or_else(|| format!("Failed to hash skill {}", source_canonical.display()))?;
    let info = inspect_skill_target_at_home(
        home,
        source_canonical,
        client,
        Some(&center_hash),
        &mut hash_cache,
    )?;
    let snapshot = find_skill_snapshot(sync_state, source_canonical, client);

    if info.is_in_place {
        if !target_enabled && !client_has_native_skill_enabled(client) {
            return Err(format!(
                "Cannot disable the original {client} skill without an agent-side enable/disable setting"
            ));
        }
        if client_has_native_skill_enabled(client) {
            if let Some(snapshot) = snapshot {
                if info.agent_enabled != snapshot.agent_enabled
                    && info.agent_enabled != target_enabled
                {
                    return Err(format!(
                        "Skill 在 {} 的启停状态已被外部修改，已阻止覆盖。请先点击「探测并同步」解决冲突。",
                        display_client_name(client)
                    ));
                }
            }
        }
        return Ok(());
    }

    if info.is_linked_root {
        return Err(format!(
            "Cannot copy a skill into the shared linked directory for {client}: {}",
            info.root.display()
        ));
    }
    if info.exists && !info.is_managed {
        if snapshot.is_none() && target_enabled && info.agent_hash == center_hash {
            return Ok(());
        }
        return Err(format!(
            "Target skill already exists and is not managed by ECPA: {}",
            info.target_dir.display()
        ));
    }
    if let Some(snapshot) = snapshot {
        if info.agent_hash != snapshot.agent_hash && info.agent_hash != center_hash {
            return Err(format!(
                "Skill 在 {} 的副本已被外部修改，已阻止覆盖。请先点击「探测并同步」或在冲突项中选择保留哪一侧。",
                display_client_name(client)
            ));
        }
        if info.agent_enabled != snapshot.agent_enabled && info.agent_enabled != target_enabled {
            return Err(format!(
                "Skill 在 {} 的启停状态已被外部修改，已阻止覆盖。请先点击「探测并同步」解决冲突。",
                display_client_name(client)
            ));
        }
    } else if info.exists && info.agent_hash != center_hash {
        return Err(format!(
            "Skill 在 {} 的已有副本与 ECPA 内容不同且无同步快照，已阻止覆盖。",
            display_client_name(client)
        ));
    }
    Ok(())
}

pub(crate) fn preflight_skill_client_sync(
    canonical: &Path,
    client: &str,
    effective_enabled: bool,
    sync_state: &AgentToolSyncState,
) -> Result<(), String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    preflight_skill_client_sync_at_home(&home, canonical, client, effective_enabled, sync_state)
}

fn apply_skill_client_sync_at_home(
    home: &Path,
    source_canonical: &Path,
    client: &str,
    target_enabled: bool,
    sync_state: &mut AgentToolSyncState,
    force_center: bool,
) -> Result<(), String> {
    if !client_supports_skills(client) {
        return Err(format!(
            "Skill synchronization is not supported for {client}"
        ));
    }
    if !force_center {
        preflight_skill_client_sync_at_home(
            home,
            source_canonical,
            client,
            target_enabled,
            sync_state,
        )?;
    }
    let source_dir = source_canonical
        .parent()
        .ok_or("Skill path has no parent directory")?;
    let dir_name = source_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("skill");
    let skill_id = crate::slugify(dir_name);
    let mut hash_cache = HashMap::new();
    let info = inspect_skill_target_at_home(home, source_canonical, client, None, &mut hash_cache)?;

    if info.is_in_place {
        if client == "codex" {
            sync_codex_skill_enabled(
                &ecpa_agents::codex_configuration_directory(home).join("config.toml"),
                source_canonical,
                &skill_selector_name(source_canonical, dir_name),
                target_enabled,
            )?;
        } else if client == "openclaw" {
            sync_skill_enabled_to_openclaw_at_path(
                &skill_id,
                target_enabled,
                &client_config_path(home, client)?,
            )?;
        } else if !target_enabled {
            return Err(format!(
                "Cannot disable the original {client} skill without an agent-side enable/disable setting"
            ));
        }
    } else {
        if info.is_linked_root {
            return Err(format!(
                "Cannot copy a skill into the shared linked directory for {client}: {}",
                info.root.display()
            ));
        }
        if target_enabled {
            if info.exists && !info.is_managed {
                let center_hash =
                    skill_tree_hash_cached(&source_canonical.to_string_lossy(), &mut hash_cache)
                        .or_else(|| skill_content_hash(&source_canonical.to_string_lossy()))
                        .unwrap_or_default();
                if info.agent_hash != center_hash {
                    return Err(format!(
                        "Target skill already exists and is not managed by ECPA: {}",
                        info.target_dir.display()
                    ));
                }
            } else {
                replace_dir_safely(source_dir, &info.target_dir, true)?;
                invalidate_skill_hash_cache(&mut hash_cache, &info.target_dir);
            }
        } else if info.exists {
            if info.is_managed {
                let mut keep = Vec::new();
                runtime_dirs(&info.target_dir, &mut keep)?;
                if !keep.is_empty() {
                    return Err(
                        "The skill has local runtime data. Its directory was preserved.".into(),
                    );
                }
                fs::remove_dir_all(&info.target_dir).map_err(|error| {
                    format!("Failed to disable {}: {error}", info.target_dir.display())
                })?;
                invalidate_skill_hash_cache(&mut hash_cache, &info.target_dir);
            } else {
                return Err(format!(
                    "Target skill already exists and is not managed by ECPA: {}",
                    info.target_dir.display()
                ));
            }
        }
        if client == "codex" {
            sync_codex_skill_enabled(
                &ecpa_agents::codex_configuration_directory(home).join("config.toml"),
                &info.target_skill_file,
                &skill_selector_name(source_canonical, dir_name),
                target_enabled,
            )?;
        } else if client == "openclaw" {
            sync_skill_enabled_to_openclaw_at_path(
                &skill_id,
                target_enabled,
                &client_config_path(home, client)?,
            )?;
        }
    }

    if client_has_native_skill_enabled(client) {
        invalidate_config(&client_config_path(home, client)?);
    }
    let center_hash = skill_tree_hash_cached(&source_canonical.to_string_lossy(), &mut hash_cache)
        .or_else(|| skill_content_hash(&source_canonical.to_string_lossy()))
        .ok_or_else(|| format!("Failed to hash skill {}", source_canonical.display()))?;
    let updated_info = inspect_skill_target_at_home(
        home,
        source_canonical,
        client,
        Some(&center_hash),
        &mut hash_cache,
    )?;
    record_skill_snapshot(
        sync_state,
        source_canonical,
        client,
        &center_hash,
        target_enabled,
        &updated_info,
    );
    Ok(())
}

pub(crate) fn sync_skill_for_client_guarded(
    canonical: &Path,
    client: &str,
    effective_enabled: bool,
    sync_state: &mut AgentToolSyncState,
    force_center: bool,
) -> Result<(), String> {
    validate_skill_client(client)?;
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    apply_skill_client_sync_at_home(
        &home,
        canonical,
        client,
        effective_enabled,
        sync_state,
        force_center,
    )
}

fn resolve_skill_conflict_at_home(
    home: &Path,
    source_canonical: &Path,
    client: &str,
    source: &str,
    skill_states: &mut BTreeMap<String, bool>,
    skill_targets: &mut BTreeMap<String, BTreeMap<String, bool>>,
    sync_state: &mut AgentToolSyncState,
) -> Result<BTreeMap<String, bool>, String> {
    let source_dir = source_canonical
        .parent()
        .ok_or("Skill path has no parent directory")?;
    let target_key = find_skill_target_key(skill_targets, source_canonical)
        .cloned()
        .unwrap_or_else(|| source_canonical.to_string_lossy().into_owned());
    let state_key = find_skill_bool_key(skill_states, source_canonical)
        .cloned()
        .unwrap_or_else(|| source_canonical.to_string_lossy().into_owned());
    let mut global_enabled = skill_states.get(&state_key).copied().unwrap_or(true);
    let mut clients = skill_targets.get(&target_key).cloned().unwrap_or_default();
    if !clients.contains_key(client) {
        return Err("Unknown skill binding".into());
    }

    match source {
        "center" => {
            let client_enabled = clients.get(client).copied().unwrap_or(true);
            clients.insert(client.to_string(), client_enabled);
            apply_skill_client_sync_at_home(
                home,
                source_canonical,
                client,
                global_enabled && client_enabled,
                sync_state,
                true,
            )?;
        }
        "agent" => {
            let mut hash_cache = HashMap::new();
            let info = inspect_skill_target_at_home(
                home,
                source_canonical,
                client,
                None,
                &mut hash_cache,
            )?;
            if !info.is_in_place && info.exists {
                if info.is_linked_root || !info.is_managed {
                    return Err("Only managed skill copies can replace an original".into());
                }
                replace_dir_safely(&info.target_dir, source_dir, false)?;
                invalidate_skill_hash_cache(&mut hash_cache, source_dir);
                set_client_enabled_preserving_others(
                    &mut global_enabled,
                    &mut clients,
                    client,
                    info.agent_enabled,
                );
            } else if !info.is_in_place && !info.exists {
                clients.insert(client.to_string(), false);
            } else {
                set_client_enabled_preserving_others(
                    &mut global_enabled,
                    &mut clients,
                    client,
                    info.agent_enabled,
                );
            }
            let center_hash =
                skill_tree_hash_cached(&source_canonical.to_string_lossy(), &mut hash_cache)
                    .or_else(|| skill_content_hash(&source_canonical.to_string_lossy()))
                    .ok_or_else(|| {
                        format!("Failed to hash skill {}", source_canonical.display())
                    })?;
            let updated_info = inspect_skill_target_at_home(
                home,
                source_canonical,
                client,
                Some(&center_hash),
                &mut hash_cache,
            )?;
            let effective = global_enabled && clients.get(client).copied().unwrap_or(false);
            record_skill_snapshot(
                sync_state,
                source_canonical,
                client,
                &center_hash,
                effective,
                &updated_info,
            );
            skill_states.insert(state_key, global_enabled);
        }
        other => return Err(format!("Unsupported conflict resolution source: {other}")),
    }

    skill_targets.insert(target_key, clients.clone());
    Ok(clients)
}

pub(crate) fn resolve_skill_conflict_with_sync(
    canonical: &Path,
    client: &str,
    source: &str,
    revision: &str,
) -> Result<BTreeMap<String, bool>, String> {
    validate_skill_client(client)?;
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut skill_states = load_skill_states()?;
    let mut skill_targets = load_skill_client_targets()?;
    let mut sync_state = load_agent_tool_sync_state()?;
    let mut cache = HashMap::new();
    let center_hash = skill_tree_hash_cached(&canonical.to_string_lossy(), &mut cache)
        .ok_or("Skill tree could not be read")?;
    let target =
        inspect_skill_target_at_home(&home, canonical, client, Some(&center_hash), &mut cache)?;
    let center_enabled = find_skill_bool_key(&skill_states, canonical)
        .and_then(|k| skill_states.get(k))
        .copied()
        .unwrap_or(true)
        && find_skill_target_key(&skill_targets, canonical)
            .and_then(|k| skill_targets.get(k))
            .and_then(|targets| targets.get(client))
            == Some(&true);
    check_revision(
        revision,
        conflict_revision(
            &target.agent_hash,
            &center_hash,
            target.agent_enabled,
            center_enabled,
        ),
    )?;
    let clients = resolve_skill_conflict_at_home(
        &home,
        canonical,
        client,
        source,
        &mut skill_states,
        &mut skill_targets,
        &mut sync_state,
    )?;
    write_skill_states(&skill_states)?;
    write_skill_client_targets(&skill_targets)?;
    write_agent_tool_sync_state(&sync_state)?;
    Ok(clients)
}

struct PendingSkillClientSync {
    client: String,
    action: SyncAction,
    info: SkillTargetInfo,
    center_enabled: bool,
    comparable_agent_hash: String,
    comparable_center_hash: String,
}

fn sync_skills_at_home(
    home: &Path,
    detected_clients: &[AgentToolClient],
    detected_skills: Vec<DetectedSkill>,
    skill_states: &mut BTreeMap<String, bool>,
    skill_targets: &mut BTreeMap<String, BTreeMap<String, bool>>,
    sync_state: &mut AgentToolSyncState,
    hash_cache: &mut HashMap<String, String>,
    result: &mut AgentToolImportResult,
    dry_run: bool,
) {
    let detected_ids: HashSet<&str> = detected_clients
        .iter()
        .filter(|client| client.skill_supported)
        .map(|client| client.id.as_str())
        .collect();
    let mut managed_paths: HashSet<(String, String)> = HashSet::new();
    let mut center_hashes: HashMap<String, String> = HashMap::new();
    let mut existing_center_keys: Vec<String> = skill_targets.keys().cloned().collect();
    existing_center_keys.sort();

    for source_key in existing_center_keys {
        let source_path = PathBuf::from(&source_key);
        let source_canonical = match crate::agent_skills::resolve_skill_file(&source_key) {
            Ok((path, _, _)) => path,
            Err(error) => {
                if source_path.exists() {
                    result.errors.push(error);
                }
                continue;
            }
        };

        let center_hash =
            match skill_tree_hash_cached(&source_canonical.to_string_lossy(), hash_cache)
                .or_else(|| skill_content_hash(&source_canonical.to_string_lossy()))
            {
                Some(hash) => hash,
                None => continue,
            };
        center_hashes.insert(source_key.clone(), center_hash.clone());
        let skill_name = source_canonical
            .parent()
            .and_then(|dir| dir.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("skill")
            .to_string();
        let state_key = find_skill_bool_key(skill_states, &source_canonical)
            .cloned()
            .unwrap_or_else(|| source_key.clone());
        let mut global_enabled = skill_states.get(&state_key).copied().unwrap_or(true);
        let mut clients = skill_targets.get(&source_key).cloned().unwrap_or_default();
        let client_entries: Vec<(String, bool)> = clients
            .iter()
            .map(|(client, enabled)| (client.clone(), *enabled))
            .collect();

        let mut pending: Vec<PendingSkillClientSync> = Vec::new();
        for (client, client_enabled) in client_entries {
            if !detected_ids.contains(client.as_str()) {
                continue;
            }
            let info = match inspect_skill_target_at_home(
                home,
                &source_canonical,
                &client,
                Some(&center_hash),
                hash_cache,
            ) {
                Ok(info) => info,
                Err(error) => {
                    result
                        .errors
                        .push(format!("{client} ({skill_name}): {error}"));
                    continue;
                }
            };
            let norm_target = if cfg!(windows) {
                portable_path_string(&info.target_skill_file).to_ascii_lowercase()
            } else {
                portable_path_string(&info.target_skill_file)
            };
            managed_paths.insert((client.clone(), norm_target));
            if let Ok(canon_target) = fs::canonicalize(&info.target_skill_file) {
                managed_paths.insert((
                    client.clone(),
                    if cfg!(windows) {
                        portable_path_string(&canon_target).to_ascii_lowercase()
                    } else {
                        portable_path_string(&canon_target)
                    },
                ));
            }
            let center_enabled = global_enabled && client_enabled;
            let comparable_agent_hash = info.agent_hash.clone();
            let comparable_center_hash = center_hash.clone();
            let snapshot = find_skill_snapshot(sync_state, &source_canonical, &client);
            let action = sync_action(
                &comparable_agent_hash,
                &comparable_center_hash,
                info.agent_enabled,
                center_enabled,
                snapshot,
            );
            let action = if !info.is_in_place
                && info.exists
                && (!info.is_managed || info.is_linked_root)
                && comparable_agent_hash != comparable_center_hash
            {
                SyncAction::Conflict
            } else if action == SyncAction::Conflict
                && snapshot.is_none()
                && !info.is_in_place
                && !center_enabled
                && !info.exists
            {
                SyncAction::Converged
            } else {
                action
            };
            pending.push(PendingSkillClientSync {
                client,
                action,
                info,
                center_enabled,
                comparable_agent_hash,
                comparable_center_hash,
            });
        }

        let content_imports: Vec<(String, String)> = pending
            .iter()
            .filter(|item| item.action == SyncAction::ImportToCenter && !item.info.is_in_place)
            .filter(|item| {
                item.info.exists
                    && item.info.is_managed
                    && !item.info.is_linked_root
                    && item.info.agent_hash != center_hash
            })
            .map(|item| (item.client.clone(), item.info.agent_hash.clone()))
            .collect();
        let distinct_import_hashes: HashSet<&str> = content_imports
            .iter()
            .map(|(_, hash)| hash.as_str())
            .collect();
        let multi_copy_content_conflict = distinct_import_hashes.len() > 1;
        let has_content_conflict = multi_copy_content_conflict
            || pending.iter().any(|item| {
                item.action == SyncAction::Conflict
                    && !item.info.is_in_place
                    && item.info.exists
                    && item.info.agent_hash != center_hash
            });

        let mut imported_content = false;
        let has_content_import = !distinct_import_hashes.is_empty();
        if !dry_run && !has_content_conflict && distinct_import_hashes.len() == 1 {
            if let Some(source_copy) = pending.iter().find(|item| {
                item.action == SyncAction::ImportToCenter
                    && !item.info.is_in_place
                    && item.info.exists
                    && item.info.agent_hash != center_hash
            }) {
                if let Some(source_dir) = source_canonical.parent() {
                    match replace_dir_safely(&source_copy.info.target_dir, source_dir, false) {
                        Ok(()) => {
                            invalidate_skill_hash_cache(hash_cache, source_dir);
                            imported_content = true;
                        }
                        Err(error) => {
                            result
                                .errors
                                .push(format!("{} ({skill_name}): {error}", source_copy.client));
                        }
                    }
                }
            }
        }
        let updated_center_hash = if imported_content {
            let refreshed = skill_tree_hash_cached(&source_canonical.to_string_lossy(), hash_cache)
                .or_else(|| skill_content_hash(&source_canonical.to_string_lossy()))
                .unwrap_or_else(|| center_hash.clone());
            center_hashes.insert(source_key.clone(), refreshed.clone());
            refreshed
        } else {
            center_hash.clone()
        };

        for item in pending {
            let is_content_import = item.action == SyncAction::ImportToCenter
                && !item.info.is_in_place
                && item.info.exists
                && item.info.agent_hash != center_hash;
            if has_content_conflict && is_content_import {
                let reason = if multi_copy_content_conflict {
                    "多个智能体副本同时被修改且内容不同，已保留各方内容。"
                } else {
                    "同一 Skill 的其他副本存在内容冲突，已暂缓拉取并保留各方内容。"
                };
                let conflict = skill_conflict_item(
                    &source_canonical,
                    &skill_name,
                    &item.client,
                    &item.comparable_agent_hash,
                    &item.comparable_center_hash,
                    item.info.agent_enabled,
                    item.center_enabled,
                    reason,
                );
                result.conflicts.push(conflict.message.clone());
                result.conflict_items.push(conflict);
                continue;
            }
            if !dry_run && has_content_import && !imported_content && is_content_import {
                continue;
            }

            match item.action {
                SyncAction::None if imported_content && !item.info.is_in_place => {
                    if !dry_run {
                        let effective =
                            global_enabled && clients.get(&item.client).copied().unwrap_or(false);
                        match apply_skill_client_sync_at_home(
                            home,
                            &source_canonical,
                            &item.client,
                            effective,
                            sync_state,
                            false,
                        ) {
                            Ok(()) => {
                                invalidate_skill_hash_cache(hash_cache, &item.info.target_dir);
                                result.pushed += 1;
                                result.updated += 1;
                            }
                            Err(error) => {
                                result
                                    .errors
                                    .push(format!("{} ({skill_name}): {error}", item.client));
                            }
                        }
                    }
                }
                SyncAction::None if imported_content && item.info.is_in_place => {
                    if !dry_run {
                        if let Ok(updated_info) = inspect_skill_target_at_home(
                            home,
                            &source_canonical,
                            &item.client,
                            Some(&updated_center_hash),
                            hash_cache,
                        ) {
                            record_skill_snapshot(
                                sync_state,
                                &source_canonical,
                                &item.client,
                                &updated_center_hash,
                                item.center_enabled,
                                &updated_info,
                            );
                        }
                    }
                }
                SyncAction::None => {}
                SyncAction::Converged => {
                    if !dry_run {
                        record_skill_snapshot(
                            sync_state,
                            &source_canonical,
                            &item.client,
                            &updated_center_hash,
                            item.center_enabled,
                            &item.info,
                        );
                    }
                }
                SyncAction::ImportToCenter => {
                    if !dry_run {
                        if !item.info.is_in_place && !item.info.exists {
                            clients.insert(item.client.clone(), false);
                        } else {
                            set_client_enabled_preserving_others(
                                &mut global_enabled,
                                &mut clients,
                                &item.client,
                                item.info.agent_enabled,
                            );
                        }
                        if let Ok(updated_info) = inspect_skill_target_at_home(
                            home,
                            &source_canonical,
                            &item.client,
                            Some(&updated_center_hash),
                            hash_cache,
                        ) {
                            let effective = global_enabled
                                && clients.get(&item.client).copied().unwrap_or(false);
                            record_skill_snapshot(
                                sync_state,
                                &source_canonical,
                                &item.client,
                                &updated_center_hash,
                                effective,
                                &updated_info,
                            );
                        }
                        result.pulled += 1;
                        result.updated += 1;
                    }
                }
                SyncAction::PushToAgent => {
                    if !dry_run {
                        let effective =
                            global_enabled && clients.get(&item.client).copied().unwrap_or(false);
                        match apply_skill_client_sync_at_home(
                            home,
                            &source_canonical,
                            &item.client,
                            effective,
                            sync_state,
                            false,
                        ) {
                            Ok(()) => {
                                invalidate_skill_hash_cache(hash_cache, &item.info.target_dir);
                                result.pushed += 1;
                                result.updated += 1;
                            }
                            Err(error) => {
                                result
                                    .errors
                                    .push(format!("{} ({skill_name}): {error}", item.client));
                            }
                        }
                    }
                }
                SyncAction::Conflict => {
                    let has_snapshot =
                        find_skill_snapshot(sync_state, &source_canonical, &item.client).is_some();
                    let reason = if has_snapshot {
                        "ECPA 与智能体侧同时发生改动且结果不同，已保留双方。"
                    } else if item.comparable_agent_hash != item.comparable_center_hash {
                        "无历史同步快照且两边文件内容不一致，已阻止自动覆盖。"
                    } else {
                        "无历史同步快照且两边启停状态不一致，已阻止自动覆盖。"
                    };
                    let conflict = skill_conflict_item(
                        &source_canonical,
                        &skill_name,
                        &item.client,
                        &item.comparable_agent_hash,
                        &item.comparable_center_hash,
                        item.info.agent_enabled,
                        item.center_enabled,
                        reason,
                    );
                    result.conflicts.push(conflict.message.clone());
                    result.conflict_items.push(conflict);
                }
            }
        }

        if !dry_run {
            skill_states.insert(state_key, global_enabled);
            skill_targets.insert(source_key, clients);
        }
    }

    if dry_run {
        return;
    }

    let mut hash_to_center_key: HashMap<(String, String), String> = HashMap::new();
    let folder = |path: &str| {
        Path::new(path)
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    for source_key in skill_targets.keys() {
        let hash = center_hashes.get(source_key).cloned();
        if let Some(hash) = hash {
            hash_to_center_key
                .entry((folder(source_key), hash))
                .or_insert_with(|| source_key.clone());
        }
    }

    for skill in detected_skills {
        let skill_path = PathBuf::from(&skill.path);
        let norm_path = if cfg!(windows) {
            portable_path_string(&skill_path).to_ascii_lowercase()
        } else {
            portable_path_string(&skill_path)
        };
        if !detected_ids.contains(skill.client.as_str())
            || !managed_paths.insert((skill.client.clone(), norm_path))
        {
            continue;
        }

        let center_key = hash_to_center_key
            .entry((folder(&skill.path), skill.hash.clone()))
            .or_insert_with(|| skill.path.clone())
            .clone();
        let center_path = PathBuf::from(&center_key);
        let center_canonical = fs::canonicalize(&center_path).unwrap_or(center_path);
        let state_key = find_skill_bool_key(skill_states, &center_canonical)
            .cloned()
            .unwrap_or_else(|| center_key.clone());
        let mut global_enabled = skill_states.get(&state_key).copied().unwrap_or(true);
        let targets = skill_targets.entry(center_key.clone()).or_default();
        if !targets.contains_key(&skill.client) {
            set_client_enabled_preserving_others(
                &mut global_enabled,
                targets,
                &skill.client,
                skill.enabled,
            );
            skill_states.insert(state_key, global_enabled);
            if let Ok(info) = inspect_skill_target_at_home(
                home,
                &center_canonical,
                &skill.client,
                Some(&skill.hash),
                hash_cache,
            ) {
                let effective = global_enabled && skill.enabled;
                record_skill_snapshot(
                    sync_state,
                    &center_canonical,
                    &skill.client,
                    &skill.hash,
                    effective,
                    &info,
                );
            }
            result.updated += 1;
        }
    }
}

pub(crate) fn auto_import_agent_tools() -> Result<AgentToolImportResult, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut hash_cache = HashMap::new();
    let detection = detect_agent_tools_with_cache(&mut hash_cache)?;
    let failed_mcp_clients: HashSet<String> = detection
        .errors
        .iter()
        .filter_map(|error| {
            let lower = error.to_ascii_lowercase();
            detection
                .clients
                .iter()
                .find(|client| {
                    client.config_paths.iter().any(|path| {
                        let path_lower = path.to_ascii_lowercase();
                        lower.starts_with(&path_lower)
                    })
                })
                .map(|client| client.id.clone())
        })
        .collect();

    let servers_path = core_base_dir()?.join("mcp-servers.json");
    let mut servers = read_servers_from_path(&servers_path)?;
    let mut skill_states = load_skill_states()?;
    let mut skill_targets = load_skill_client_targets()?;
    let mut sync_state = load_agent_tool_sync_state()?;

    let mut result = AgentToolImportResult {
        clients: detection.clients.clone(),
        errors: detection.errors.clone(),
        ..Default::default()
    };

    sync_mcp_servers_at_home(
        &home,
        &detection.clients,
        detection.mcp_servers,
        &failed_mcp_clients,
        &mut servers,
        &mut sync_state,
        &mut result,
        false,
    );
    write_servers_to_path(&servers_path, &servers)?;

    sync_skills_at_home(
        &home,
        &detection.clients,
        detection.skills,
        &mut skill_states,
        &mut skill_targets,
        &mut sync_state,
        &mut hash_cache,
        &mut result,
        false,
    );
    write_skill_states(&skill_states)?;
    write_skill_client_targets(&skill_targets)?;
    write_agent_tool_sync_state(&sync_state)?;
    Ok(result)
}

pub(crate) fn get_agent_tool_sync_conflicts() -> Result<Vec<AgentToolSyncConflict>, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    // 只读冲突检测仅核查已纳管条目，不再触发全盘未纳管 Skill 扫描与重哈希。
    let clients = detect_agent_tool_clients()?;
    let servers_path = core_base_dir()?.join("mcp-servers.json");
    let mut servers = read_servers_from_path(&servers_path)?;
    let mut skill_states = load_skill_states()?;
    let mut skill_targets = load_skill_client_targets()?;
    let mut sync_state = load_agent_tool_sync_state()?;
    let mut hash_cache = HashMap::new();
    let empty_failed = HashSet::new();
    let mut result = AgentToolImportResult::default();
    sync_mcp_servers_at_home(
        &home,
        &clients,
        Vec::new(),
        &empty_failed,
        &mut servers,
        &mut sync_state,
        &mut result,
        true,
    );
    sync_skills_at_home(
        &home,
        &clients,
        Vec::new(),
        &mut skill_states,
        &mut skill_targets,
        &mut sync_state,
        &mut hash_cache,
        &mut result,
        true,
    );
    Ok(result.conflict_items)
}

fn client_config_path(home: &Path, id: &str) -> Result<PathBuf, String> {
    if id == "zcode" {
        return Ok(zcode_mcp_config_path(home));
    }
    if id == "claude-code" {
        return Ok(home.join(".claude.json"));
    }
    let paths = client_config_paths(home, id);
    paths
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .or_else(|| paths.into_iter().next())
        .ok_or_else(|| format!("No configuration path found for {id}"))
}

fn sync_codex_mcp(path: &Path, server: &McpServer, enabled: bool) -> Result<(), String> {
    ensure_parent(path)?;
    let existing = read_optional_text(path)?;
    let mut document = existing
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| "Corrupt Codex config.toml. Check the TOML syntax.")?;
    if server.transport == "sse" {
        return Err("Codex requires Streamable HTTP or stdio".into());
    }
    let servers = document
        .entry("mcp_servers")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_mut()
        .ok_or("Codex mcp_servers must be a table")?;
    let entry = servers
        .entry(&server.name)
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_mut()
        .ok_or_else(|| format!("Codex mcp_servers.{} must be a table", server.name))?;
    entry.remove("type");
    let mut args = toml_edit::Array::new();
    for arg in &server.args {
        args.push(arg.as_str())
    }
    match server.transport.as_str() {
        "stdio" => {
            entry["command"] = toml_edit::value(server.command.clone().unwrap_or_default());
            entry["args"] = toml_edit::value(args);
            let mut env = toml_edit::InlineTable::new();
            for (key, value) in &server.env {
                env.insert(key, value.as_str().into());
            }
            entry["env"] = toml_edit::Item::Value(toml_edit::Value::InlineTable(env));
            entry.remove("url");
            entry.remove("transport");
            entry.remove("http_headers");
            entry.remove("env_http_headers");
            entry.remove("bearer_token_env_var");
        }
        "http" | "sse" => {
            entry["url"] = toml_edit::value(server.url.clone().unwrap_or_default());
            entry.remove("transport");
            let mut headers = toml_edit::InlineTable::new();
            for (key, value) in &server.headers {
                headers.insert(key, value.as_str().into());
            }
            entry["http_headers"] = toml_edit::Item::Value(toml_edit::Value::InlineTable(headers));
            entry.remove("command");
            entry.remove("args");
            entry.remove("env");
            entry.remove("cwd");
            entry.remove("env_vars");
        }
        _ => return Err(format!("Unsupported MCP transport: {}", server.transport)),
    }
    entry["enabled"] = toml_edit::value(enabled);
    write_config(path, document.to_string().as_bytes())
}

fn opencode_mcp_entry(server: &McpServer, enabled: bool) -> Value {
    if server.transport == "stdio" {
        let command = std::iter::once(server.command.clone().unwrap_or_default())
            .chain(server.args.iter().cloned())
            .collect::<Vec<_>>();
        json!({
            "type": "local",
            "command": command,
            "environment": server.env,
            "enabled": enabled,
        })
    } else {
        json!({
            "type": "remote",
            "url": server.url.clone().unwrap_or_default(),
            "headers": server.headers,
            "enabled": enabled,
        })
    }
}

fn openclaw_mcp_entry(server: &McpServer, enabled: bool) -> Value {
    if server.transport == "stdio" {
        json!({
            "command": server.command.clone().unwrap_or_default(),
            "args": server.args,
            "env": server.env,
            "enabled": enabled,
        })
    } else {
        json!({
            "url": server.url.clone().unwrap_or_default(),
            "transport": if server.transport == "http" { "streamable-http" } else { "sse" },
            "headers": server.headers,
            "enabled": enabled,
        })
    }
}

fn zcode_mcp_entry(server: &McpServer, enabled: bool) -> Value {
    let mut entry = standard_mcp_entry(server)
        .as_object()
        .cloned()
        .unwrap_or_default();
    entry.insert("type".into(), json!(server.transport));
    entry.insert("enabled".into(), json!(enabled));
    Value::Object(entry)
}

fn standard_mcp_entry(server: &McpServer) -> Value {
    if server.transport == "stdio" {
        json!({
            "command": server.command.clone().unwrap_or_default(),
            "args": server.args,
            "env": server.env,
        })
    } else {
        json!({
            "type": server.transport,
            "url": server.url.clone().unwrap_or_default(),
            "headers": server.headers,
        })
    }
}

fn gemini_list_contains(root: &Value, list: &str, name: &str) -> Result<Option<bool>, String> {
    let Some(value) = root.get("mcp").and_then(|mcp| mcp.get(list)) else {
        return Ok(None);
    };
    let entries = value
        .as_array()
        .ok_or_else(|| format!("Gemini mcp.{list} must be an array"))?;
    Ok(Some(entries.iter().any(|item| item.as_str() == Some(name))))
}

fn gemini_allowed(root: &Value, name: &str) -> Result<bool, String> {
    Ok(gemini_list_contains(root, "allowed", name)?.unwrap_or(true))
}

fn gemini_excluded(root: &Value, name: &str) -> Result<bool, String> {
    Ok(gemini_list_contains(root, "excluded", name)?.unwrap_or(false))
}

fn set_gemini_exclusion(root: &mut Value, name: &str, excluded: bool) -> Result<(), String> {
    if gemini_excluded(root, name)? == excluded {
        return Ok(());
    }
    let map = root
        .as_object_mut()
        .ok_or("Expected a Gemini settings object")?;
    let list = ensure_object(map, "mcp")?
        .entry("excluded")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("Gemini mcp.excluded must be an array")?;
    list.retain(|value| value.as_str() != Some(name));
    if excluded {
        list.push(json!(name));
    }
    Ok(())
}

fn sync_json_mcp(
    path: &Path,
    server: &McpServer,
    client: &str,
    enabled: bool,
) -> Result<(), String> {
    let mut root = read_json_value(path)?;
    let before = root.clone();
    if client == "gemini-cli" {
        if enabled && !gemini_allowed(&root, &server.name)? {
            return Err("Gemini CLI mcp.allowed does not include this server".into());
        }
        set_gemini_exclusion(&mut root, &server.name, !enabled)?;
    }
    let object = root
        .as_object_mut()
        .ok_or_else(|| format!("{} configuration root must be an object", path.display()))?;
    let servers = match client {
        "openclaw" | "zcode" => ensure_object(ensure_object(object, "mcp")?, "servers")?,
        "opencode" => ensure_object(object, "mcp")?,
        _ => ensure_object(object, "mcpServers")?,
    };
    if !enabled && !client_has_native_mcp_enabled(client) {
        servers.remove(&server.name);
    } else {
        let mut next = match client {
            "zcode" => zcode_mcp_entry(server, enabled),
            "openclaw" => openclaw_mcp_entry(server, enabled),
            "opencode" => opencode_mcp_entry(server, enabled),
            "antigravity-cli" | "gemini-cli" if server.transport != "stdio" => {
                let key = match (client, server.transport.as_str()) {
                    ("antigravity-cli", "http") => "serverUrl",
                    ("gemini-cli", "http") => "httpUrl",
                    ("gemini-cli", "sse") => "url",
                    _ => return Err("Antigravity requires Streamable HTTP or stdio".into()),
                };
                json!({ (key): server.url, "headers": server.headers })
            }
            _ => standard_mcp_entry(server),
        };
        if client == "antigravity-cli" {
            next["disabled"] = json!(!enabled);
        }
        let entry = ensure_object(servers, &server.name)?;
        // Keep per-agent timeout, approval, tool selection, OAuth and extension settings local.
        for field in [
            "type",
            "transport",
            "command",
            "args",
            "env",
            "environment",
            "headers",
            "http_headers",
            "url",
            "httpUrl",
            "serverUrl",
            "enabled",
        ] {
            entry.remove(field);
        }
        entry.extend(next.as_object().ok_or("Expected an MCP entry")?.clone());
    }
    if root == before {
        return Ok(());
    }
    write_json_value(path, &root)
}

fn sync_mcp_server_for_client_at_home(
    home: &Path,
    server: &McpServer,
    client: &str,
    effective: bool,
) -> Result<(), String> {
    if !client_supports_mcp(client) {
        return Err(format!("MCP synchronization is not supported for {client}"));
    }
    let path = client_config_path(home, client)?;
    invalidate_config(&path);
    let mut local = server.clone();
    local.name = server.agent_name(client).to_owned();
    let server = &local;
    if client == "codex" {
        sync_codex_mcp(&path, server, effective)
    } else {
        sync_json_mcp(&path, server, client, effective)
    }
}

fn remove_mcp_server_from_client_at_home(
    home: &Path,
    server: &McpServer,
    client: &str,
) -> Result<(), String> {
    let path = client_config_path(home, client)?;
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    let name = server.agent_name(client);
    if client == "codex" {
        let existing = read_optional_text(&path)?;
        let mut document = existing
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| "Corrupt Codex config.toml. Check the TOML syntax.")?;
        if let Some(servers) = document
            .get_mut("mcp_servers")
            .and_then(toml_edit::Item::as_table_mut)
        {
            servers.remove(name);
        }
        write_config(&path, document.to_string().as_bytes())
    } else {
        let mut root = read_json_value(&path)?;
        if client == "gemini-cli" {
            set_gemini_exclusion(&mut root, name, false)?;
        }
        let object = root
            .as_object_mut()
            .ok_or("Expected an agent configuration object")?;
        match client {
            "openclaw" | "zcode" => {
                if let Some(servers) = object
                    .get_mut("mcp")
                    .and_then(|value| value.get_mut("servers"))
                    .and_then(Value::as_object_mut)
                {
                    servers.remove(name);
                }
            }
            "opencode" => {
                if let Some(servers) = object.get_mut("mcp").and_then(Value::as_object_mut) {
                    servers.remove(name);
                }
            }
            _ => {
                if let Some(servers) = object.get_mut("mcpServers").and_then(Value::as_object_mut) {
                    servers.remove(name);
                }
            }
        }
        write_json_value(&path, &root)
    }
}

fn is_temp_artifact_name(name: &std::ffi::OsStr) -> bool {
    let text = name.to_string_lossy();
    text == ".ecpa-managed" || text.starts_with(".ecpa-tmp-") || text.starts_with(".ecpa-bak-")
}

fn copy_dir_filtered(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target)
        .map_err(|error| format!("Failed to create {}: {error}", target.display()))?;
    for entry in fs::read_dir(source)
        .map_err(|error| format!("Failed to read {}: {error}", source.display()))?
    {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if is_temp_artifact_name(&name) {
            continue;
        }
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        let destination = target.join(&name);
        if is_linked_directory(&entry.path()) {
            return Err(format!(
                "Linked skill item is not copied: {}",
                entry.path().display()
            ));
        }
        if file_type.is_dir() {
            if should_skip_skill_tree_dir(&name) {
                continue;
            }
            copy_dir_filtered(&entry.path(), &destination)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), destination)
                .map_err(|error| format!("Failed to copy skill file: {error}"))?;
        }
    }
    Ok(())
}

// Collect before swapping. Skipped folders belong to the destination, including when
// their parent no longer exists in the incoming tree. Never discard them on an error.
fn runtime_dirs(dir: &Path, found: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|err| err.to_string())? {
        let entry = entry.map_err(|err| err.to_string())?;
        let path = entry.path();
        if is_linked_directory(&path) {
            return Err(format!(
                "Cannot replace a skill containing a link: {}",
                path.display()
            ));
        }
        if !entry.file_type().map_err(|err| err.to_string())?.is_dir() {
            continue;
        }
        if should_skip_skill_tree_dir(&entry.file_name()) {
            found.push(path);
        } else {
            runtime_dirs(&path, found)?;
        }
    }
    Ok(())
}

fn unique_sibling_dir(parent: &Path, prefix: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!("{prefix}-{}-{seq}", std::process::id()))
}

fn replace_dir_safely(source: &Path, target: &Path, mark_managed: bool) -> Result<(), String> {
    let source_resolved = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    let target_resolved = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    if source_resolved == target_resolved {
        return Ok(());
    }
    if !source.join("SKILL.md").is_file()
        || is_linked_directory(source)
        || is_linked_directory(target)
        || target_resolved.starts_with(&source_resolved)
        || source_resolved.starts_with(&target_resolved)
    {
        return Err("Cannot replace a linked, nested or incomplete skill directory".into());
    }
    let mut keep = Vec::new();
    if target.exists() {
        runtime_dirs(target, &mut keep)?;
    }
    let parent = target
        .parent()
        .ok_or_else(|| format!("Target directory has no parent: {}", target.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Failed to create {}: {error}", parent.display()))?;

    let tmp_dir = unique_sibling_dir(parent, ".ecpa-tmp");
    fs::create_dir(&tmp_dir).map_err(|e| format!("Cannot stage skill: {e}"))?;
    if let Err(error) = copy_dir_filtered(source, &tmp_dir) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(error);
    }
    if mark_managed {
        if let Err(error) = fs::write(tmp_dir.join(".ecpa-managed"), b"managed-by-ecpa\n") {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(format!("Failed to mark managed skill: {error}"));
        }
    }

    if target.exists() {
        let backup_dir = unique_sibling_dir(parent, ".ecpa-bak");
        if let Err(error) = fs::rename(target, &backup_dir) {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(format!(
                "Failed to prepare replacement for {}: {error}",
                target.display()
            ));
        }
        if let Err(error) = fs::rename(&tmp_dir, target) {
            let _ = fs::rename(&backup_dir, target);
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(format!("Failed to replace {}: {error}", target.display()));
        }
        for dst in keep {
            let rel = dst.strip_prefix(target).map_err(|err| err.to_string())?;
            let src = backup_dir.join(rel);
            if let Err(err) = fs::create_dir_all(dst.parent().ok_or("Invalid runtime path")?)
                .and_then(|_| fs::rename(&src, &dst))
            {
                return Err(format!(
                    "Runtime files retained at {}: {err}",
                    backup_dir.display()
                ));
            }
        }
        let _ = fs::remove_dir_all(&backup_dir);
    } else if let Err(error) = fs::rename(&tmp_dir, target) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!("Failed to create {}: {error}", target.display()));
    }
    Ok(())
}

fn is_linked_directory(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn portable_path_string(path: &Path) -> String {
    let value = path.to_string_lossy();
    value
        .strip_prefix(r"\\?\")
        .unwrap_or(value.as_ref())
        .to_owned()
}

fn same_skill_path(a: &Path, b: &Path) -> bool {
    if !cfg!(windows) {
        return a == b;
    }
    portable_path_string(a)
        .replace('\\', "/")
        .eq_ignore_ascii_case(&portable_path_string(b).replace('\\', "/"))
}

fn sync_codex_skill_enabled(
    path: &Path,
    skill_path: &Path,
    skill_name: &str,
    enabled: bool,
) -> Result<(), String> {
    ensure_parent(path)?;
    let existing = read_optional_text(path)?;
    let mut document = existing
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| "Corrupt Codex config.toml. Check the TOML syntax.")?;
    let skills = document
        .entry("skills")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_mut()
        .ok_or("Codex skills must be a table")?;
    let configs = skills
        .entry("config")
        .or_insert(toml_edit::Item::ArrayOfTables(
            toml_edit::ArrayOfTables::new(),
        ))
        .as_array_of_tables_mut()
        .ok_or("Codex skills.config must be an array of tables")?;
    let selector = portable_path_string(skill_path);
    // Codex uses the last matching selector. Never mutate a name-wide rule when
    // the requested operation targets just one SKILL.md.
    let last_match = configs
        .iter()
        .enumerate()
        .filter_map(|(index, config)| {
            let by_path = config
                .get("path")
                .and_then(toml_edit::Item::as_str)
                .is_some_and(|raw| same_skill_path(Path::new(raw), skill_path));
            let by_name = config
                .get("name")
                .and_then(toml_edit::Item::as_str)
                .is_some_and(|name| name == skill_name);
            (by_path || by_name).then_some((index, by_path))
        })
        .last();
    if let Some((index, true)) = last_match {
        configs.get_mut(index).ok_or("Missing Codex skill rule")?["enabled"] =
            toml_edit::value(enabled);
    } else {
        let mut config = toml_edit::Table::new();
        config["path"] = toml_edit::value(selector);
        config["enabled"] = toml_edit::value(enabled);
        configs.push(config);
    }
    write_config(path, document.to_string().as_bytes())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_agent_tool_clients_command(
    options: Option<ToolOptions>,
) -> Result<Vec<AgentToolClient>, String> {
    with_tools(options, false, || detect_agent_tool_clients())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn detect_agent_tools_command(
    options: Option<ToolOptions>,
) -> Result<AgentToolDetection, String> {
    with_tools(options, false, || detect_agent_tools())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn auto_import_agent_tools_command(
    options: Option<ToolOptions>,
) -> Result<AgentToolImportResult, String> {
    with_tools(options, true, || auto_import_agent_tools())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_agent_tool_sync_conflicts_command(
    options: Option<ToolOptions>,
) -> Result<Vec<AgentToolSyncConflict>, String> {
    with_tools(options, false, || get_agent_tool_sync_conflicts())
}

#[cfg(test)]
mod regression;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn test_server(name: &str) -> McpServer {
        McpServer {
            id: String::new(),
            name: name.into(),
            transport: "stdio".into(),
            command: Some("npx".into()),
            args: vec!["-y".into(), name.into()],
            env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            enabled: true,
            description: None,
            clients: BTreeMap::from([("zcode".into(), true)]),
            client_names: BTreeMap::new(),
        }
    }

    #[test]
    fn zcode_mcp_servers_are_detected_and_synced() {
        let dir = TempDir::new("zcode-mcp");
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "mcp": {
                    "servers": {
                        "demo": {
                            "type": "stdio",
                            "command": "npx",
                            "args": ["-y", "demo"],
                            "enabled": false
                        }
                    }
                },
                "plugins": { "keep": true }
            }))
            .unwrap(),
        )
        .unwrap();

        let servers = parse_mcp_file("zcode", &path).unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "demo");
        assert!(!servers[0].enabled);
        assert_eq!(servers[0].clients.get("zcode"), Some(&false));

        let mut server = test_server("demo");
        sync_json_mcp(&path, &server, "zcode", true).unwrap();
        let root = read_json_value(&path).unwrap();
        assert_eq!(root["plugins"]["keep"], true);
        assert_eq!(root["mcp"]["servers"]["demo"]["type"], "stdio");
        assert_eq!(root["mcp"]["servers"]["demo"]["enabled"], true);

        server.enabled = false;
        sync_json_mcp(&path, &server, "zcode", false).unwrap();
        let root = read_json_value(&path).unwrap();
        assert_eq!(root["mcp"]["servers"]["demo"]["enabled"], false);
        assert_eq!(root["plugins"]["keep"], true);
    }

    #[test]
    fn codex_skill_config_is_upserted_without_dropping_other_keys() {
        let dir = TempDir::new("codex-skill-config");
        let path = dir.path().join("config.toml");
        let skill_path = dir.path().join("skills/demo/SKILL.md");
        fs::create_dir_all(skill_path.parent().unwrap()).unwrap();
        fs::write(&skill_path, "# Demo").unwrap();
        fs::write(
            &path,
            "model = \"test-model\"\n\n[mcp_servers.keep]\ncommand = \"keep\"\n",
        )
        .unwrap();

        sync_codex_skill_enabled(&path, &skill_path, "demo", false).unwrap();
        let document: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(document["model"].as_str(), Some("test-model"));
        assert_eq!(
            document["mcp_servers"]["keep"]["command"].as_str(),
            Some("keep")
        );
        let configs = document["skills"]["config"].as_array().unwrap();
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0]["enabled"].as_bool(), Some(false));
        assert!(configs[0]["path"].as_str().unwrap().ends_with("SKILL.md"));

        sync_codex_skill_enabled(&path, &skill_path, "demo", true).unwrap();
        let document: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let configs = document["skills"]["config"].as_array().unwrap();
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0]["enabled"].as_bool(), Some(true));
        assert_eq!(
            document["mcp_servers"]["keep"]["command"].as_str(),
            Some("keep")
        );
    }

    #[test]
    fn mcp_key_ignores_unrelated_transport_fields() {
        let mut a = test_server("demo");
        a.url = Some("https://stale.example/mcp".into());
        a.headers.insert("X-Old".into(), "1".into());
        let b = test_server("demo");
        assert_eq!(mcp_key(&a), mcp_key(&b));
    }

    #[test]
    fn bidirectional_mcp_sync_pulls_agent_change_pushes_center_and_reports_conflict() {
        let dir = TempDir::new("bidir-mcp");
        let home = dir.path();
        let zcode_cfg = zcode_mcp_config_path(home);
        fs::create_dir_all(zcode_cfg.parent().unwrap()).unwrap();

        let mut center = test_server("demo");
        center.id = "mcp-demo".into();
        sync_mcp_server_for_client_at_home(home, &center, "zcode", true).unwrap();

        let mut sync_state = AgentToolSyncState::default();
        record_mcp_snapshot(&mut sync_state, &center.id, "zcode", &center, true);
        let detected = vec![AgentToolClient {
            id: "zcode".into(),
            name: "ZCode".into(),
            installed: true,
            detected: true,
            config_paths: vec![zcode_cfg.to_string_lossy().into_owned()],
            mcp_supported: true,
            skill_supported: true,
            skills_path: None,
        }];

        // 1) Agent side edits args -> pulled to center
        let mut edited = center.clone();
        edited.args = vec!["-y".into(), "demo@2".into()];
        sync_json_mcp(&zcode_cfg, &edited, "zcode", true).unwrap();
        let mut servers = vec![center.clone()];
        let mut res = AgentToolImportResult::default();
        sync_mcp_servers_at_home(
            home,
            &detected,
            Vec::new(),
            &HashSet::new(),
            &mut servers,
            &mut sync_state,
            &mut res,
            false,
        );
        assert_eq!(res.pulled, 1);
        assert!(res.conflicts.is_empty());
        assert_eq!(servers[0].args, vec!["-y", "demo@2"]);

        // 2) Center side edits args -> pushed to agent
        servers[0].args = vec!["-y".into(), "demo@3".into()];
        let mut res = AgentToolImportResult::default();
        sync_mcp_servers_at_home(
            home,
            &detected,
            Vec::new(),
            &HashSet::new(),
            &mut servers,
            &mut sync_state,
            &mut res,
            false,
        );
        assert_eq!(res.pushed, 1);
        assert!(res.conflicts.is_empty());
        let agent_after = read_mcp_server_from_client_at_home(home, "zcode", "demo")
            .unwrap()
            .unwrap();
        assert_eq!(agent_after.args, vec!["-y", "demo@3"]);

        // 3) Both sides edit differently -> conflict reported, neither overwritten
        let mut agent_edit = servers[0].clone();
        agent_edit.args = vec!["-y".into(), "agent-branch".into()];
        sync_json_mcp(&zcode_cfg, &agent_edit, "zcode", true).unwrap();
        servers[0].args = vec!["-y".into(), "center-branch".into()];
        let mut res = AgentToolImportResult::default();
        sync_mcp_servers_at_home(
            home,
            &detected,
            Vec::new(),
            &HashSet::new(),
            &mut servers,
            &mut sync_state,
            &mut res,
            false,
        );
        assert_eq!(res.conflicts.len(), 1);
        assert_eq!(res.conflict_items.len(), 1);
        assert_eq!(servers[0].args, vec!["-y", "center-branch"]);
        let agent_preserved = read_mcp_server_from_client_at_home(home, "zcode", "demo")
            .unwrap()
            .unwrap();
        assert_eq!(agent_preserved.args, vec!["-y", "agent-branch"]);

        // 4) Preflight write also refuses overwrite while conflict exists
        let err = preflight_mcp_client_write_at_home(home, &servers[0], "zcode", true, &sync_state)
            .unwrap_err();
        assert!(err.contains("外部修改"));
    }

    #[test]
    fn guarded_skill_sync_protects_hand_edits_and_pulls_back_without_marker() {
        let dir = TempDir::new("bidir-skill");
        let home = dir.path();
        let center_skill = home.join(".openclaw/skills/demo-skill/SKILL.md");
        let claude_skill_dir = home.join(".claude/skills/demo-skill");
        fs::create_dir_all(center_skill.parent().unwrap()).unwrap();
        fs::write(&center_skill, "# Demo v1\n").unwrap();
        let center_canon = fs::canonicalize(&center_skill).unwrap();

        let mut sync_state = AgentToolSyncState::default();
        apply_skill_client_sync_at_home(
            home,
            &center_canon,
            "claude-code",
            true,
            &mut sync_state,
            false,
        )
        .unwrap();
        assert!(claude_skill_dir.join(".ecpa-managed").is_file());

        // Hand-edit managed copy
        fs::write(
            claude_skill_dir.join("SKILL.md"),
            "# Demo edited in Claude\n",
        )
        .unwrap();
        let err = preflight_skill_client_sync_at_home(
            home,
            &center_canon,
            "claude-code",
            true,
            &sync_state,
        )
        .unwrap_err();
        assert!(err.contains("外部修改"));

        // Resolve from agent pulls content back to center without leaking .ecpa-managed
        let mut skill_states =
            BTreeMap::from([(center_canon.to_string_lossy().into_owned(), true)]);
        let mut skill_targets = BTreeMap::from([(
            center_canon.to_string_lossy().into_owned(),
            BTreeMap::from([("claude-code".to_string(), true)]),
        )]);
        resolve_skill_conflict_at_home(
            home,
            &center_canon,
            "claude-code",
            "agent",
            &mut skill_states,
            &mut skill_targets,
            &mut sync_state,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&center_canon).unwrap(),
            "# Demo edited in Claude\n"
        );
        assert!(!center_canon
            .parent()
            .unwrap()
            .join(".ecpa-managed")
            .exists());
        assert!(claude_skill_dir.join(".ecpa-managed").is_file());
    }

    #[test]
    fn replace_dir_safely_swaps_content_and_excludes_marker() {
        let dir = TempDir::new("safe-replace");
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("SKILL.md"), "new").unwrap();
        fs::write(src.join(".ecpa-managed"), "marker").unwrap();
        fs::write(dst.join("SKILL.md"), "old").unwrap();
        fs::write(dst.join("obsolete.txt"), "remove").unwrap();

        replace_dir_safely(&src, &dst, false).unwrap();
        assert_eq!(fs::read_to_string(dst.join("SKILL.md")).unwrap(), "new");
        assert!(!dst.join("obsolete.txt").exists());
        assert!(!dst.join(".ecpa-managed").exists());
    }

    #[test]
    fn codex_mcp_servers_and_implicit_http_are_parsed() {
        let dir = TempDir::new("codex-mcp-parse");
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            r#"
[mcp_servers.alpha]
command = "npx"
args = ["-y", "alpha"]
enabled = false

[mcp_servers.beta]
url = "http://127.0.0.1:8377/mcp"
http_headers = { Authorization = "Bearer test" }
"#,
        )
        .unwrap();

        let servers = parse_mcp_file("codex", &path).unwrap();
        assert_eq!(servers.len(), 2);
        let alpha = servers.iter().find(|s| s.name == "alpha").unwrap();
        assert_eq!(alpha.transport, "stdio");
        assert!(!alpha.enabled);
        assert_eq!(alpha.clients.get("codex"), Some(&false));

        let beta = servers.iter().find(|s| s.name == "beta").unwrap();
        assert_eq!(beta.transport, "http");
        assert_eq!(beta.url.as_deref(), Some("http://127.0.0.1:8377/mcp"));
        assert!(beta.enabled);
        assert_eq!(
            beta.headers.get("Authorization").map(String::as_str),
            Some("Bearer test")
        );
    }

    #[test]
    fn skill_tree_hash_skips_heavy_dirs_and_preserves_them_on_center_replace() {
        let dir = TempDir::new("skill-skip-heavy");
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir_all(src.join("scripts/_queue")).unwrap();
        fs::create_dir_all(src.join("scripts/__pycache__")).unwrap();
        fs::create_dir_all(dst.join("scripts/_queue")).unwrap();
        fs::write(src.join("SKILL.md"), "# Demo v2\n").unwrap();
        fs::write(src.join("scripts/main.py"), "print(1)\n").unwrap();
        fs::write(src.join("scripts/_queue/job1.json"), "{}").unwrap();
        fs::write(src.join("scripts/__pycache__/main.pyc"), "bin").unwrap();
        fs::write(dst.join("SKILL.md"), "# Demo v1\n").unwrap();
        fs::write(dst.join("scripts/_queue/keep.json"), "{\"keep\":true}").unwrap();

        let mut cache = HashMap::new();
        let src_skill = src.join("SKILL.md");
        let h1 = skill_tree_hash_cached(&src_skill.to_string_lossy(), &mut cache).unwrap();
        fs::write(src.join("scripts/_queue/job2.json"), "{}").unwrap();
        invalidate_skill_hash_cache(&mut cache, &src);
        let h2 = skill_tree_hash_cached(&src_skill.to_string_lossy(), &mut cache).unwrap();
        assert_eq!(h1, h2);

        fs::write(src.join("scripts/main.py"), "print(2)\n").unwrap();
        invalidate_skill_hash_cache(&mut cache, &src);
        let h3 = skill_tree_hash_cached(&src_skill.to_string_lossy(), &mut cache).unwrap();
        assert_ne!(h1, h3);

        replace_dir_safely(&src, &dst, false).unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("SKILL.md")).unwrap(),
            "# Demo v2\n"
        );
        assert!(dst.join("scripts/main.py").is_file());
        assert!(!dst.join("scripts/__pycache__").exists());
        assert!(dst.join("scripts/_queue/keep.json").is_file());
        assert!(!dst.join("scripts/_queue/job1.json").exists());
    }
}
