use crate::agent_skills::{scan_root, skill_content_hash, sync_skill_enabled_to_openclaw_at_path};
use crate::mcp_servers::{generate_slug, read_servers_from_path, write_servers_to_path, McpServer};
use crate::{deduplicate_with, home_directory};
use ecpa_agents::{agent_config_paths, find_agent_executable};
use ecpa_core::{
    core_base_dir, ensure_json_object_entry, write_bytes_atomically, AgentClient, ALL_AGENT_CLIENTS,
};
use ecpa_runtime::sha256_bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolDetection {
    pub clients: Vec<AgentToolClient>,
    pub mcp_servers: Vec<DetectedMcpServer>,
    pub skills: Vec<DetectedSkill>,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolImportResult {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub clients: Vec<AgentToolClient>,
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
            .filter(|path| path.file_name().and_then(|name| name.to_str()) != Some("_meta.json"))
            .collect(),
        _ => AgentClient::parse(id)
            .map(|client| agent_config_paths(client, home))
            .unwrap_or_default(),
    };
    paths.sort();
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
        "opencode" => Some(home.join(".config").join("opencode").join("skills")),
        "openclaw" => Some(home.join(".openclaw").join("skills")),
        "antigravity-cli" => agent_config_paths(AgentClient::AntigravityCli, home)
            .into_iter()
            .next()
            .and_then(|path| path.parent().map(|dir| dir.join("skills"))),
        "zcode" => zcode_mcp_config_path(home)
            .parent()
            .and_then(Path::parent)
            .map(|dir| dir.join("skills")),
        "gemini-cli" => Some(home.join(".gemini").join("skills")),
        _ => None,
    }
}

fn client_skill_roots(home: &Path, id: &str) -> Vec<PathBuf> {
    if id == "openclaw" {
        let mut roots = vec![
            home.join(".openclaw/skills"),
            home.join(".openclaw/plugin-skills"),
        ];
        if let Ok(entries) = fs::read_dir(home.join(".openclaw/agents")) {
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

pub(crate) fn detect_agent_tool_clients() -> Result<Vec<AgentToolClient>, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let mut clients = Vec::new();
    for id in client_ids() {
        let Some(name) = client_name(id) else {
            continue;
        };
        let paths = client_config_paths(&home, id);
        let existing: Vec<PathBuf> = paths
            .iter()
            .filter(|path| path.is_file())
            .cloned()
            .collect();
        if existing.is_empty() {
            continue;
        }
        let installed = if id == "gemini-cli" {
            true
        } else if let Ok(client) = AgentClient::parse(id) {
            find_agent_executable(client, &home).is_some() || !existing.is_empty()
        } else {
            false
        };
        if !installed {
            continue;
        }
        clients.push(AgentToolClient {
            id: id.to_string(),
            name: name.to_string(),
            installed,
            detected: true,
            config_paths: existing
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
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
    if !path.exists() {
        return Ok(json!({}));
    }
    let content = fs::read_to_string(path)
        .map_err(|error| format!("Failed to read {}: {error}", path.display()))?;
    if content.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&content)
        .or_else(|_| json5::from_str(&content))
        .map_err(|error| format!("Corrupt JSON configuration {}: {error}", path.display()))
}

fn write_json_value(path: &Path, value: &Value) -> Result<(), String> {
    ensure_parent(path)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    write_bytes_atomically(path, &bytes)
}

fn ensure_object<'a>(root: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    if !root.get(key).is_some_and(Value::is_object) {
        root.insert(key.to_string(), json!({}));
    }
    root.get_mut(key)
        .and_then(Value::as_object_mut)
        .expect("object was just normalized")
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
    let transport = normalize_transport(
        object
            .get("type")
            .or_else(|| object.get("transport"))
            .and_then(Value::as_str),
    );
    let raw_command = object.get("command");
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
    let enabled = object
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let server = McpServer {
        id: String::new(),
        name: name.to_string(),
        transport,
        command,
        args,
        env: string_map(object.get("env").or_else(|| object.get("environment"))),
        url: object
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string),
        headers: string_map(object.get("headers").or_else(|| object.get("http_headers"))),
        enabled,
        description: object
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        clients: BTreeMap::from([(client.to_string(), enabled)]),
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
    let payload = json!({
        "transport": server.transport,
        "command": server.command,
        "args": server.args,
        "env": server.env,
        "url": server.url,
        "headers": server.headers,
    });
    sha256_bytes(serde_json::to_vec(&payload).unwrap_or_default().as_slice())
}

fn parse_mcp_file(client: &str, path: &Path) -> Result<Vec<McpServer>, String> {
    let root = if client == "codex" {
        let content = fs::read_to_string(path)
            .map_err(|error| format!("Failed to read {}: {error}", path.display()))?;
        let value: toml::Value = toml::from_str(&content)
            .map_err(|error| format!("Corrupt Codex config.toml: {error}"))?;
        serde_json::to_value(value).map_err(|error| error.to_string())?
    } else {
        read_json_value(path)?
    };
    let servers = match client {
        "opencode" => root.get("mcp"),
        "openclaw" | "zcode" => root.get("mcp").and_then(|value| value.get("servers")),
        _ => root.get("mcpServers"),
    };
    let Some(servers) = servers.and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    Ok(servers
        .iter()
        .filter_map(|(name, value)| mcp_server_from_value(client, name, value))
        .collect())
}

pub(crate) fn detect_agent_tools() -> Result<AgentToolDetection, String> {
    let clients = detect_agent_tool_clients()?;
    let mut mcp_servers = Vec::new();
    let mut skills = Vec::new();
    let mut errors = Vec::new();
    for client in &clients {
        if client.mcp_supported {
            for config_path in &client.config_paths {
                let path = PathBuf::from(config_path);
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
                    let Some(key) = skill_content_hash(&entry.path) else {
                        continue;
                    };
                    skills.push(DetectedSkill {
                        key,
                        client: client.id.clone(),
                        name: entry.name,
                        path: entry.path,
                        description: entry.description,
                        enabled: entry.enabled,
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

pub(crate) fn auto_import_agent_tools() -> Result<AgentToolImportResult, String> {
    let detection = detect_agent_tools()?;
    let path = core_base_dir()?.join("mcp-servers.json");
    let mut servers = read_servers_from_path(&path)?;
    let mut by_key: HashMap<String, usize> = servers
        .iter()
        .enumerate()
        .map(|(index, server)| (mcp_key(server), index))
        .collect();
    let mut result = AgentToolImportResult {
        clients: detection.clients.clone(),
        errors: detection.errors.clone(),
        ..Default::default()
    };
    for detected in detection.mcp_servers {
        if let Some(&index) = by_key.get(&detected.key) {
            let server = &mut servers[index];
            for (client, enabled) in detected.server.clients {
                server.clients.entry(client).or_insert(enabled);
            }
            result.updated += 1;
        } else {
            let mut server = detected.server;
            server.name = unique_server_name(&server.name, &detected.client, &servers);
            server.id = deduplicate_with(&generate_slug(&server.name), |id| {
                servers.iter().any(|server| server.id == *id)
            });
            by_key.insert(detected.key, servers.len());
            servers.push(server);
            result.added += 1;
        }
    }
    write_servers_to_path(&path, &servers)?;

    let mut skill_targets = crate::agent_skills::load_skill_client_targets()?;
    let mut skills_by_key: HashMap<String, (String, BTreeMap<String, bool>)> = HashMap::new();
    for skill in detection.skills {
        let entry = skills_by_key
            .entry(skill.key)
            .or_insert_with(|| (skill.path, BTreeMap::new()));
        entry.1.insert(skill.client, skill.enabled);
    }
    for (key, (path, clients)) in skills_by_key {
        let target = skill_targets.entry(path).or_default();
        for (client, enabled) in clients {
            target.entry(client).or_insert(enabled);
        }
        result.updated += 1;
        let _ = key;
    }
    crate::agent_skills::write_skill_client_targets(&skill_targets)?;
    Ok(result)
}

fn client_config_path(home: &Path, id: &str) -> Result<PathBuf, String> {
    if id == "zcode" {
        return Ok(zcode_mcp_config_path(home));
    }
    if id == "claude-code" {
        return Ok(home.join(".claude.json"));
    }
    let mut paths = client_config_paths(home, id);
    if id == "antigravity-cli" {
        return paths
            .into_iter()
            .find(|path| path.file_name().and_then(|name| name.to_str()) == Some("settings.json"))
            .ok_or_else(|| format!("No configuration path found for {id}"));
    }
    paths
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .or_else(|| paths.into_iter().next())
        .ok_or_else(|| format!("No configuration path found for {id}"))
}

fn sync_codex_mcp(path: &Path, server: &McpServer, enabled: bool) -> Result<(), String> {
    ensure_parent(path)?;
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut document = existing
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("Corrupt Codex config.toml: {error}"))?;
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
                env.insert(key, value.as_str().into())
            }
            entry["env"] = toml_edit::Item::Value(toml_edit::Value::InlineTable(env));
            entry.remove("url");
            entry.remove("transport");
            entry.remove("http_headers");
        }
        "http" | "sse" => {
            entry["url"] = toml_edit::value(server.url.clone().unwrap_or_default());
            entry["transport"] = toml_edit::value(server.transport.clone());
            let mut headers = toml_edit::InlineTable::new();
            for (key, value) in &server.headers {
                headers.insert(key, value.as_str().into())
            }
            entry["http_headers"] = toml_edit::Item::Value(toml_edit::Value::InlineTable(headers));
            entry.remove("command");
            entry.remove("args");
            entry.remove("env");
        }
        _ => return Err(format!("Unsupported MCP transport: {}", server.transport)),
    }
    entry["enabled"] = toml_edit::value(enabled);
    write_bytes_atomically(path, document.to_string().as_bytes())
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

fn sync_json_mcp(
    path: &Path,
    server: &McpServer,
    client: &str,
    enabled: bool,
) -> Result<(), String> {
    let mut root = read_json_value(path)?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| format!("{} configuration root must be an object", path.display()))?;
    match client {
        "openclaw" | "zcode" => {
            let servers = ensure_object(ensure_object(object, "mcp"), "servers");
            let entry = if client == "zcode" {
                zcode_mcp_entry(server, enabled)
            } else {
                openclaw_mcp_entry(server, enabled)
            };
            servers.insert(server.name.clone(), entry);
        }
        "opencode" => {
            let servers = ensure_object(object, "mcp");
            servers.insert(server.name.clone(), opencode_mcp_entry(server, enabled));
        }
        _ => {
            let servers = ensure_object(object, "mcpServers");
            if enabled {
                servers.insert(server.name.clone(), standard_mcp_entry(server));
            } else {
                servers.remove(&server.name);
            }
        }
    }
    write_json_value(path, &root)
}

pub(crate) fn sync_mcp_server_for_client(
    server: &McpServer,
    client: &str,
    enabled: bool,
) -> Result<(), String> {
    if !client_supports_mcp(client) {
        return Err(format!("MCP synchronization is not supported for {client}"));
    }
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let path = client_config_path(&home, client)?;
    let effective = server.enabled && enabled;
    if client == "codex" {
        sync_codex_mcp(&path, server, effective)
    } else {
        sync_json_mcp(&path, server, client, effective)
    }
}

pub(crate) fn sync_mcp_server_for_clients(server: &McpServer) -> Result<(), String> {
    for (client, enabled) in &server.clients {
        sync_mcp_server_for_client(server, client, *enabled)?;
    }
    Ok(())
}

pub(crate) fn remove_mcp_server_from_client(
    server: &McpServer,
    client: &str,
) -> Result<(), String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let path = client_config_path(&home, client)?;
    if client == "codex" {
        ensure_parent(&path)?;
        let existing = fs::read_to_string(&path).unwrap_or_default();
        let mut document = existing
            .parse::<toml_edit::DocumentMut>()
            .map_err(|error| format!("Corrupt Codex config.toml: {error}"))?;
        if let Some(servers) = document
            .get_mut("mcp_servers")
            .and_then(toml_edit::Item::as_table_mut)
        {
            servers.remove(&server.name);
        }
        write_bytes_atomically(&path, document.to_string().as_bytes())
    } else {
        let mut root = read_json_value(&path)?;
        let Some(object) = root.as_object_mut() else {
            return Ok(());
        };
        match client {
            "openclaw" | "zcode" => {
                if let Some(servers) = object
                    .get_mut("mcp")
                    .and_then(|value| value.get_mut("servers"))
                    .and_then(Value::as_object_mut)
                {
                    servers.remove(&server.name);
                }
            }
            "opencode" => {
                if let Some(servers) = object.get_mut("mcp").and_then(Value::as_object_mut) {
                    servers.remove(&server.name);
                }
            }
            _ => {
                if let Some(servers) = object.get_mut("mcpServers").and_then(Value::as_object_mut) {
                    servers.remove(&server.name);
                }
            }
        }
        write_json_value(&path, &root)
    }
}

fn copy_dir_recursive(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target)
        .map_err(|error| format!("Failed to create {}: {error}", target.display()))?;
    for entry in fs::read_dir(source)
        .map_err(|error| format!("Failed to read {}: {error}", source.display()))?
    {
        let entry = entry.map_err(|error| error.to_string())?;
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        let destination = target.join(entry.file_name());
        if file_type.is_dir() && !file_type.is_symlink() {
            copy_dir_recursive(&entry.path(), &destination)?;
        } else if file_type.is_file() || file_type.is_symlink() {
            fs::copy(entry.path(), destination)
                .map_err(|error| format!("Failed to copy skill file: {error}"))?;
        }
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
        .into_owned()
}

fn sync_codex_skill_enabled(path: &Path, skill_path: &Path, enabled: bool) -> Result<(), String> {
    ensure_parent(path)?;
    let existing = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("Failed to read {}: {error}", path.display())),
    };
    let mut document = existing
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("Corrupt Codex config.toml: {error}"))?;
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
    let mut matched = false;
    for config in configs.iter_mut() {
        let matches = config
            .get("path")
            .and_then(toml_edit::Item::as_str)
            .is_some_and(|value| {
                let value = portable_path_string(Path::new(value));
                if cfg!(windows) {
                    value.eq_ignore_ascii_case(&selector)
                } else {
                    value == selector
                }
            });
        if matches {
            config["enabled"] = toml_edit::value(enabled);
            matched = true;
            break;
        }
    }
    if !matched {
        let mut config = toml_edit::Table::new();
        config["path"] = toml_edit::value(selector);
        config["enabled"] = toml_edit::value(enabled);
        configs.push(config);
    }
    write_bytes_atomically(path, document.to_string().as_bytes())
}

pub(crate) fn sync_skill_for_client(
    skill_path: &Path,
    client: &str,
    enabled: bool,
) -> Result<(), String> {
    if !client_supports_skills(client) {
        return Err(format!(
            "Skill synchronization is not supported for {client}"
        ));
    }
    validate_skill_client(client)?;
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let source = fs::canonicalize(skill_path)
        .map_err(|error| format!("Failed to resolve skill path: {error}"))?;
    if source.file_name().and_then(|name| name.to_str()) != Some("SKILL.md") {
        return Err("Skill path must point to SKILL.md".into());
    }
    let source_dir = source
        .parent()
        .ok_or("Skill path has no parent directory")?;
    let skill_name = crate::slugify(
        source_dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("skill"),
    );
    let Some(root) = client_skills_path(&home, client) else {
        return Ok(());
    };
    let target = root.join(source_dir.file_name().unwrap_or_default());
    let source_resolved = fs::canonicalize(source_dir).unwrap_or_else(|_| source_dir.to_path_buf());
    let target_resolved = fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
    if source_resolved == target_resolved {
        if client == "codex" {
            sync_codex_skill_enabled(
                &ecpa_agents::codex_configuration_directory(&home).join("config.toml"),
                &source,
                enabled,
            )?;
        }
        if client == "openclaw" {
            sync_skill_enabled_to_openclaw_at_path(
                &skill_name,
                enabled,
                &client_config_path(&home, client)?,
            )?;
        }
        if enabled || client == "codex" || client == "openclaw" {
            return Ok(());
        }
        return Err(format!(
            "Cannot disable the original {client} skill without an agent-side enable/disable setting"
        ));
    }
    if is_linked_directory(&root) {
        return Err(format!(
            "Cannot copy a skill into the shared linked directory for {client}: {}",
            root.display()
        ));
    }
    let marker = target.join(".ecpa-managed");
    if enabled {
        if target.exists() && !marker.exists() {
            return Err(format!(
                "Target skill already exists and is not managed by ECPA: {}",
                target.display()
            ));
        }
        if target.exists() {
            fs::remove_dir_all(&target)
                .map_err(|error| format!("Failed to replace {}: {error}", target.display()))?
        }
        copy_dir_recursive(source_dir, &target)?;
        fs::write(&marker, b"managed-by-ecpa\n")
            .map_err(|error| format!("Failed to mark managed skill: {error}"))?;
    } else if target.exists() {
        if marker.exists() {
            fs::remove_dir_all(&target)
                .map_err(|error| format!("Failed to disable {}: {error}", target.display()))?;
        } else {
            return Err(format!(
                "Target skill already exists and is not managed by ECPA: {}",
                target.display()
            ));
        }
    }
    if client == "codex" {
        sync_codex_skill_enabled(
            &ecpa_agents::codex_configuration_directory(&home).join("config.toml"),
            &target.join("SKILL.md"),
            enabled,
        )?;
    }
    if client == "openclaw" {
        sync_skill_enabled_to_openclaw_at_path(
            &skill_name,
            enabled,
            &client_config_path(&home, client)?,
        )?;
    }
    Ok(())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_agent_tool_clients_command() -> Result<Vec<AgentToolClient>, String> {
    detect_agent_tool_clients()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn detect_agent_tools_command() -> Result<AgentToolDetection, String> {
    detect_agent_tools()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn auto_import_agent_tools_command() -> Result<AgentToolImportResult, String> {
    auto_import_agent_tools()
}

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

        sync_codex_skill_enabled(&path, &skill_path, false).unwrap();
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

        sync_codex_skill_enabled(&path, &skill_path, true).unwrap();
        let document: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let configs = document["skills"]["config"].as_array().unwrap();
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0]["enabled"].as_bool(), Some(true));
        assert_eq!(
            document["mcp_servers"]["keep"]["command"].as_str(),
            Some("keep")
        );
    }
}
