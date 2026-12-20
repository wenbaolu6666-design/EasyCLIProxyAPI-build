use crate::{home_directory, slugify};
use ecpa_core::{core_base_dir, write_bytes_atomically};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolClient {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub config_path: Option<String>,
    pub mcp_supported: bool,
    pub skill_supported: bool,
    pub skills_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentToolSyncResult {
    pub client: String,
    pub config_path: String,
    pub synced: bool,
    pub message: String,
}

const SUPPORTED_CLIENTS: [(&str, &str); 5] = [
    ("codex", "Codex"),
    ("opencode", "OpenCode"),
    ("openclaw", "OpenClaw"),
    ("antigravity-cli", "Antigravity CLI"),
    ("zcode", "ZCode"),
];

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn client_config_path(home: &Path, client: &str) -> Option<PathBuf> {
    match client {
        "codex" => Some(
            env_path("CODEX_HOME")
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
        ),
        "opencode" => env_path("OPENCODE_CONFIG")
            .or_else(|| {
                env_path("OPENCODE_CONFIG_DIR").map(|dir| {
                    let json = dir.join("opencode.json");
                    if json.exists() {
                        json
                    } else {
                        dir.join("opencode.jsonc")
                    }
                })
            })
            .or_else(|| {
                Some(
                    env_path("XDG_CONFIG_HOME")
                        .unwrap_or_else(|| home.join(".config"))
                        .join("opencode")
                        .join("opencode.json"),
                )
            }),
        "openclaw" => env_path("OPENCLAW_CONFIG_PATH")
            .or_else(|| env_path("OPENCLAW_STATE_DIR").map(|dir| dir.join("openclaw.json")))
            .or_else(|| {
                env_path("OPENCLAW_HOME").map(|dir| dir.join(".openclaw").join("openclaw.json"))
            })
            .or_else(|| Some(home.join(".openclaw").join("openclaw.json"))),
        "antigravity-cli" => Some(
            home.join(".gemini")
                .join("antigravity-cli")
                .join("settings.json"),
        ),
        "zcode" => Some(home.join(".zcode").join("v2").join("provider_config.json")),
        _ => None,
    }
}

fn client_skills_path(home: &Path, client: &str) -> Option<PathBuf> {
    match client {
        "openclaw" => Some(home.join(".openclaw").join("skills")),
        "codex" => Some(home.join(".codex").join("skills")),
        "opencode" => Some(home.join(".config").join("opencode").join("skills")),
        "antigravity-cli" => Some(home.join(".gemini").join("antigravity-cli").join("skills")),
        "zcode" => Some(home.join(".zcode").join("skills")),
        _ => None,
    }
}

fn normalize_client(value: &str) -> Result<String, String> {
    let id = value.trim().to_ascii_lowercase();
    if SUPPORTED_CLIENTS
        .iter()
        .any(|(candidate, _)| *candidate == id)
    {
        Ok(id)
    } else {
        Err(format!("Unsupported agent client: {value}"))
    }
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    }
    Ok(())
}

fn read_json_object(path: &Path, label: &str) -> Result<Map<String, Value>, String> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let content = fs::read_to_string(path).map_err(|e| format!("Failed to read {label}: {e}"))?;
    if content.trim().is_empty() {
        return Ok(Map::new());
    }
    serde_json::from_str::<Value>(&content)
        .or_else(|_| json5::from_str::<Value>(&content))
        .map_err(|e| format!("Corrupt {label}: {e}"))?
        .as_object()
        .cloned()
        .ok_or_else(|| format!("{label} root must be an object"))
}

fn write_json_object(path: &Path, root: &Map<String, Value>) -> Result<(), String> {
    ensure_parent(path)?;
    let bytes = serde_json::to_vec_pretty(root).map_err(|e| e.to_string())?;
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

fn mcp_entry(server: &crate::mcp_servers::McpServer, openclaw: bool) -> Value {
    let transport = server.transport.trim().to_ascii_lowercase();
    match transport.as_str() {
        "stdio" => json!({
            "command": server.command.clone().unwrap_or_default(),
            "args": server.args,
            "env": server.env,
            "enabled": server.enabled,
        }),
        "http" | "sse" => json!({
            "url": server.url.clone().unwrap_or_default(),
            "transport": if openclaw && transport == "http" { String::from("streamable-http") } else { transport.clone() },
            "headers": server.headers,
            "enabled": server.enabled,
        }),
        _ => json!({}),
    }
}

fn sync_codex_mcp(path: &Path, server: &crate::mcp_servers::McpServer) -> Result<(), String> {
    ensure_parent(path)?;
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut doc = existing
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| format!("Corrupt Codex config.toml: {e}"))?;
    let servers = doc
        .entry("mcp_servers")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_mut()
        .ok_or("Codex mcp_servers must be a table")?;
    let entry = servers
        .entry(&server.name)
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_mut()
        .ok_or_else(|| format!("Codex mcp_servers.{} must be a table", server.name))?;
    let transport = server.transport.trim().to_ascii_lowercase();
    let mut args = toml_edit::Array::new();
    for arg in &server.args {
        args.push(arg.as_str());
    }
    match transport.as_str() {
        "stdio" => {
            entry["command"] = toml_edit::value(server.command.clone().unwrap_or_default());
            entry["args"] = toml_edit::value(args);
            entry.remove("url");
            entry.remove("transport");
        }
        "http" | "sse" => {
            entry["url"] = toml_edit::value(server.url.clone().unwrap_or_default());
            entry["transport"] = toml_edit::value(transport);
            entry.remove("command");
            entry.remove("args");
        }
        _ => return Err(format!("Unsupported MCP transport: {}", server.transport)),
    }
    entry["enabled"] = toml_edit::value(server.enabled);
    write_bytes_atomically(path, doc.to_string().as_bytes())
}

fn opencode_mcp_entry(server: &crate::mcp_servers::McpServer) -> Value {
    let transport = server.transport.trim().to_ascii_lowercase();
    if transport == "stdio" {
        let args = server.args.clone();
        let command = vec![server.command.clone().unwrap_or_default()]
            .into_iter()
            .chain(args);
        let mut entry = json!({
            "type": "local",
            "command": command.collect::<Vec<_>>(),
            "enabled": server.enabled,
        });
        if !server.env.is_empty() {
            entry["environment"] = json!(server.env);
        }
        entry
    } else {
        json!({
            "type": "remote",
            "url": server.url.clone().unwrap_or_default(),
            "headers": server.headers,
            "enabled": server.enabled,
        })
    }
}

fn sync_openclaw_mcp(path: &Path, server: &crate::mcp_servers::McpServer) -> Result<(), String> {
    let mut root = read_json_object(path, "OpenClaw configuration")?;
    let servers = ensure_object(ensure_object(&mut root, "mcp"), "servers");
    servers.insert(server.name.clone(), mcp_entry(server, true));
    write_json_object(path, &root)
}
fn sync_json_mcp(
    path: &Path,
    server: &crate::mcp_servers::McpServer,
    client: &str,
) -> Result<(), String> {
    let mut root = read_json_object(path, &format!("{client} configuration"))?;
    if client == "openclaw" {
        return sync_openclaw_mcp(path, server);
    } else {
        let servers = ensure_object(&mut root, "mcp");
        let mut entry = opencode_mcp_entry(server);
        if let Some(object) = entry.as_object_mut() {
            let transport = server.transport.to_ascii_lowercase();
            object.insert(
                "type".into(),
                json!(if transport == "stdio" {
                    "local"
                } else {
                    "remote"
                }),
            );
            if transport == "stdio" {
                object.remove("url");
                object.remove("transport");
            } else {
                object.remove("command");
                object.remove("args");
                object.remove("env");
            }
        }
        servers.insert(server.name.clone(), entry);
    }
    write_json_object(path, &root)
}

fn sync_mcp_one(
    client: &str,
    home: &Path,
    server: &crate::mcp_servers::McpServer,
) -> Result<AgentToolSyncResult, String> {
    let client = normalize_client(client)?;
    if !matches!(client.as_str(), "codex" | "opencode" | "openclaw") {
        return Ok(AgentToolSyncResult {
            client,
            config_path: String::new(),
            synced: false,
            message: "MCP config projection is not available for this client yet".into(),
        });
    }
    let path =
        client_config_path(home, &client).ok_or_else(|| format!("No config path for {client}"))?;
    if client == "codex" {
        sync_codex_mcp(&path, server)?;
    } else {
        sync_json_mcp(&path, server, &client)?;
    }
    Ok(AgentToolSyncResult {
        client,
        config_path: path.to_string_lossy().into_owned(),
        synced: true,
        message: "MCP server synchronized".into(),
    })
}

pub(crate) fn sync_mcp_server_for_clients(
    server: &crate::mcp_servers::McpServer,
    clients: &[String],
) -> Result<Vec<AgentToolSyncResult>, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let targets = if clients.is_empty() {
        vec!["openclaw".to_string()]
    } else {
        clients
            .iter()
            .map(|c| normalize_client(c))
            .collect::<Result<Vec<_>, _>>()?
    };
    targets
        .into_iter()
        .map(|client| sync_mcp_one(&client, &home, server))
        .collect()
}

fn copy_dir_recursive(source: &Path, target: &Path) -> Result<(), String> {
    if target.exists() {
        fs::remove_dir_all(target)
            .map_err(|e| format!("Failed to replace {}: {e}", target.display()))?;
    }
    fs::create_dir_all(target)
        .map_err(|e| format!("Failed to create {}: {e}", target.display()))?;
    for entry in
        fs::read_dir(source).map_err(|e| format!("Failed to read {}: {e}", source.display()))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let dest = target.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_dir_recursive(&entry.path(), &dest)?;
        } else {
            fs::copy(entry.path(), dest).map_err(|e| format!("Failed to copy skill file: {e}"))?;
        }
    }
    Ok(())
}

pub(crate) fn sync_skill_for_clients(
    skill_name: &str,
    source_path: &Path,
    enabled: bool,
    clients: &[String],
) -> Result<Vec<AgentToolSyncResult>, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    let targets = if clients.is_empty() {
        vec!["openclaw".to_string()]
    } else {
        clients
            .iter()
            .map(|c| normalize_client(c))
            .collect::<Result<Vec<_>, _>>()?
    };
    let skill_dir = source_path
        .parent()
        .ok_or("Skill path has no parent directory")?;
    let mut out = Vec::new();
    for client in targets {
        if !matches!(
            client.as_str(),
            "codex" | "opencode" | "openclaw" | "antigravity-cli" | "zcode"
        ) {
            out.push(AgentToolSyncResult {
                client,
                config_path: String::new(),
                synced: false,
                message: "Skill projection is not available for this client yet".into(),
            });
            continue;
        }
        let config_path = client_config_path(&home, &client)
            .ok_or_else(|| format!("No config path for {client}"))?;
        if client == "openclaw" {
            crate::agent_skills::sync_skill_enabled_to_openclaw_at_path(
                skill_name,
                enabled,
                &config_path,
            )?;
        }
        if let Some(skills_root) = client_skills_path(&home, &client) {
            fs::create_dir_all(&skills_root)
                .map_err(|e| format!("Failed to create {} skills directory: {e}", client))?;
            let target = skills_root.join(skill_dir.file_name().unwrap_or_default());
            let target_resolved = fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
            let source_resolved =
                fs::canonicalize(skill_dir).unwrap_or_else(|_| skill_dir.to_path_buf());
            if target_resolved != source_resolved {
                copy_dir_recursive(skill_dir, &target)?;
            }
        }
        out.push(AgentToolSyncResult {
            client,
            config_path: config_path.to_string_lossy().into_owned(),
            synced: true,
            message: "Skill synchronized".into(),
        });
    }
    Ok(out)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_agent_tool_clients_command() -> Result<Vec<AgentToolClient>, String> {
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    Ok(SUPPORTED_CLIENTS
        .iter()
        .map(|(id, name)| {
            let config = client_config_path(&home, id);
            let skills = client_skills_path(&home, id);
            AgentToolClient {
                id: (*id).to_string(),
                name: (*name).to_string(),
                installed: config.as_ref().is_some_and(|p| p.exists())
                    || skills.as_ref().is_some_and(|p| p.exists()),
                config_path: config.map(|p| p.to_string_lossy().into_owned()),
                mcp_supported: matches!(*id, "codex" | "opencode" | "openclaw"),
                skill_supported: matches!(
                    *id,
                    "codex" | "opencode" | "openclaw" | "antigravity-cli" | "zcode"
                ),
                skills_path: skills.map(|p| p.to_string_lossy().into_owned()),
            }
        })
        .collect())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn sync_mcp_server_to_clients(
    id: String,
    clients: Vec<String>,
) -> Result<Vec<AgentToolSyncResult>, String> {
    let core_path = core_base_dir()?.join("mcp-servers.json");
    let server = crate::mcp_servers::read_servers_from_path(&core_path)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    sync_mcp_server_for_clients(&server, &clients)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn sync_skill_to_clients(
    path: String,
    path_enabled: Option<bool>,
    clients: Vec<String>,
) -> Result<Vec<AgentToolSyncResult>, String> {
    let skill_path = fs::canonicalize(PathBuf::from(path))
        .map_err(|e| format!("Failed to resolve skill path: {e}"))?;
    if skill_path.file_name().and_then(|n| n.to_str()) != Some("SKILL.md") {
        return Err("Skill path must point to SKILL.md".into());
    }
    let body = fs::read_to_string(&skill_path).map_err(|e| e.to_string())?;
    let name = crate::agent_skills::parse_frontmatter(&body)
        .0
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| {
            skill_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("skill")
                .to_string()
        });
    sync_skill_for_clients(
        &slugify(&name),
        &skill_path,
        path_enabled.unwrap_or(true),
        &clients,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_servers::McpServer;
    use std::collections::BTreeMap;

    fn server(name: &str, transport: &str) -> McpServer {
        McpServer {
            id: format!("id-{name}"),
            name: name.into(),
            transport: transport.into(),
            command: (transport == "stdio").then_some("echo".into()),
            args: vec!["hello".into()],
            env: BTreeMap::new(),
            url: (transport != "stdio").then_some("https://example.test/mcp".into()),
            headers: BTreeMap::new(),
            enabled: true,
            description: None,
            clients: vec![],
        }
    }

    #[test]
    fn codex_mcp_sync_preserves_unrelated_config_and_replaces_entry() {
        let dir = crate::test_support::TempDir::new("agent_tools_codex");
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "model = \"keep\"\n[mcp_servers.old]\ncommand = \"old\"\n",
        )
        .unwrap();
        sync_codex_mcp(&path, &server("demo", "stdio")).unwrap();
        let parsed: toml_edit::DocumentMut = fs::read_to_string(&path).unwrap().parse().unwrap();
        assert_eq!(parsed["model"].as_str(), Some("keep"));
        assert_eq!(
            parsed["mcp_servers"]["demo"]["command"].as_str(),
            Some("echo")
        );
        assert_eq!(
            parsed["mcp_servers"]["old"]["command"].as_str(),
            Some("old")
        );
    }

    #[test]
    fn opencode_mcp_sync_uses_local_command_array() {
        let dir = crate::test_support::TempDir::new("agent_tools_opencode");
        let path = dir.path().join("opencode.json");
        fs::write(&path, "{\"$schema\":\"keep\",\"mcp\":{\"old\":{}}}").unwrap();
        sync_json_mcp(&path, &server("demo", "stdio"), "opencode").unwrap();
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["$schema"], "keep");
        assert_eq!(parsed["mcp"]["demo"]["type"], "local");
        assert_eq!(parsed["mcp"]["demo"]["command"], json!(["echo", "hello"]));
        assert!(parsed["mcp"]["old"].is_object());
    }

    #[test]
    fn openclaw_mcp_sync_keeps_legacy_shape() {
        let dir = crate::test_support::TempDir::new("agent_tools_openclaw");
        let path = dir.path().join("openclaw.json");
        sync_openclaw_mcp(&path, &server("demo", "http")).unwrap();
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            parsed["mcp"]["servers"]["demo"]["transport"],
            "streamable-http"
        );
    }
}
