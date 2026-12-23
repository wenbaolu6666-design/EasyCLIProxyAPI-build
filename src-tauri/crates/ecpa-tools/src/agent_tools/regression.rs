use super::*;
use crate::test_support::TempDir;

fn client(home: &Path, id: &str) -> AgentToolClient {
    AgentToolClient {
        id: id.into(),
        name: display_client_name(id),
        installed: true,
        detected: true,
        mcp_supported: true,
        skill_supported: true,
        skills_path: None,
        config_paths: vec![client_config_path(home, id)
            .unwrap()
            .to_string_lossy()
            .into_owned()],
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn sync(
    home: &Path,
    ids: &[&str],
    center: &mut Vec<McpServer>,
    state: &mut AgentToolSyncState,
) -> AgentToolImportResult {
    let clients: Vec<_> = ids.iter().map(|id| client(home, id)).collect();
    let mut detected = Vec::new();
    for c in &clients {
        let path = Path::new(&c.config_paths[0]);
        if path.is_file() {
            for server in parse_mcp_file(&c.id, path).unwrap() {
                detected.push(DetectedMcpServer {
                    key: mcp_key(&server),
                    client: c.id.clone(),
                    config_path: c.config_paths[0].clone(),
                    server,
                });
            }
        }
    }
    let mut result = AgentToolImportResult::default();
    sync_mcp_servers_at_home(
        home,
        &clients,
        detected,
        &HashSet::new(),
        center,
        state,
        &mut result,
        false,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    result
}

#[test]
fn aliases_survive_repeated_sync_and_propagate_edits_under_the_original_keys() {
    let dir = TempDir::new("mcp_alias");
    let home = dir.path();
    let codex = client_config_path(home, "codex").unwrap();
    let zcode = client_config_path(home, "zcode").unwrap();
    let ids = ["codex", "zcode"];
    write(&codex, "[mcp_servers.files]\ncommand = 'demo'\n");
    write(
        &zcode,
        r#"{"mcp":{"servers":{"fs":{"command":"demo","timeout":900}}}}"#,
    );
    let (mut center, mut state) = (Vec::new(), AgentToolSyncState::default());
    assert_eq!(sync(home, &ids, &mut center, &mut state).added, 1);
    assert_eq!(center.len(), 1);
    let next = sync(home, &ids, &mut center, &mut state);
    assert_eq!(
        (next.added, next.updated, next.pulled, next.pushed),
        (0, 0, 0, 0)
    );
    assert_eq!(center[0].clients.get("zcode"), Some(&true));
    write(&codex, "[mcp_servers.files]\ncommand = 'edited'\n");
    let result = sync(home, &ids, &mut center, &mut state);
    assert_eq!((result.pulled, result.pushed), (1, 1));
    let config = read_json_value(&zcode).unwrap();
    assert_eq!(config["mcp"]["servers"]["fs"]["command"], "edited");
    assert_eq!(config["mcp"]["servers"]["fs"]["timeout"], 900);
    assert!(config["mcp"]["servers"].get("files").is_none());
    assert_eq!(sync(home, &ids, &mut center, &mut state).updated, 0);
}

#[test]
fn same_name_different_commands_remain_distinct_across_syncs() {
    let dir = TempDir::new("same_name");
    let home = dir.path();
    let ids = ["codex", "zcode"];
    write(
        &client_config_path(home, "codex").unwrap(),
        "[mcp_servers.dev]\ncommand = 'one'\n",
    );
    write(
        &client_config_path(home, "zcode").unwrap(),
        r#"{"mcp":{"servers":{"dev":{"command":"two"}}}}"#,
    );
    let (mut center, mut state) = (Vec::new(), AgentToolSyncState::default());
    assert_eq!(sync(home, &ids, &mut center, &mut state).added, 2);
    for _ in 0..3 {
        assert_eq!(sync(home, &ids, &mut center, &mut state).updated, 0);
        assert_eq!(center.len(), 2);
        assert!(center.iter().all(|s| s.clients.values().all(|x| *x)));
    }
}

#[test]
fn antigravity_reads_global_file_and_toggles_native_disabled_flag() {
    let dir = TempDir::new("agy_mcp");
    let home = dir.path();
    let config = home.join(".gemini/config/mcp_config.json");
    let settings = home.join(".gemini/antigravity-cli/settings.json");
    write(&settings, r#"{"unrelated":"keep"}"#);
    write(
        &config,
        r#"{"mcpServers":{"design":{"serverUrl":"https://example.test/mcp","disabled":true,"disabledTools":["archive"]}}}"#,
    );
    assert_eq!(client_config_path(home, "antigravity-cli").unwrap(), config);
    let server = parse_mcp_file("antigravity-cli", &config)
        .unwrap()
        .remove(0);
    assert_eq!(server.transport, "http");
    assert!(!server.enabled);
    for enabled in [true, false] {
        sync_mcp_server_for_client_at_home(home, &server, "antigravity-cli", enabled).unwrap();
        let data = read_json_value(&config).unwrap();
        let entry = &data["mcpServers"]["design"];
        assert_eq!(entry["disabled"], !enabled);
        assert_eq!(entry["disabledTools"], json!(["archive"]));
        assert_eq!(entry["serverUrl"], "https://example.test/mcp");
    }
    assert_eq!(
        fs::read_to_string(settings).unwrap(),
        r#"{"unrelated":"keep"}"#
    );
}

#[test]
fn gemini_preserves_sse_http_and_native_exclusions() {
    let dir = TempDir::new("gemini_mcp");
    let path = dir.path().join("settings.json");
    write(
        &path,
        r#"{"mcp":{"excluded":["other","api"]},"mcpServers":{"api":{"httpUrl":"https://example.test/mcp","trust":false},"events":{"url":"https://example.test/sse"}}}"#,
    );
    let servers = parse_mcp_file("gemini-cli", &path).unwrap();
    assert_eq!(servers.len(), 2);
    let api = servers.iter().find(|s| s.name == "api").unwrap();
    assert_eq!(api.transport, "http");
    assert!(!api.enabled);
    assert_eq!(
        servers
            .iter()
            .find(|s| s.name == "events")
            .unwrap()
            .transport,
        "sse"
    );
    sync_json_mcp(&path, api, "gemini-cli", true).unwrap();
    let root = read_json_value(&path).unwrap();
    assert_eq!(root["mcp"]["excluded"], json!(["other"]));
    assert_eq!(root["mcpServers"]["api"]["trust"], false);
    assert_eq!(
        root["mcpServers"]["api"]["httpUrl"],
        "https://example.test/mcp"
    );
}

#[test]
fn external_delete_and_edit_do_not_resurrect_a_removed_server() {
    let dir = TempDir::new("mcp_delete");
    let home = dir.path();
    let codex = client_config_path(home, "codex").unwrap();
    let zcode = client_config_path(home, "zcode").unwrap();
    let ids = ["codex", "zcode"];
    write(&codex, "[mcp_servers.dev]\ncommand = 'one'\n");
    write(&zcode, r#"{"mcp":{"servers":{"dev":{"command":"one"}}}}"#);
    let (mut center, mut state) = (Vec::new(), AgentToolSyncState::default());
    sync(home, &ids, &mut center, &mut state);
    write(&zcode, r#"{"mcp":{"servers":{}}}"#);
    sync(home, &ids, &mut center, &mut state);
    assert_eq!(center[0].clients["zcode"], false);
    write(&codex, "[mcp_servers.dev]\ncommand = 'two'\n");
    sync(home, &ids, &mut center, &mut state);
    assert!(parse_mcp_file("zcode", &zcode).unwrap().is_empty());
    assert_eq!(sync(home, &ids, &mut center, &mut state).updated, 0);
}

#[test]
fn shared_skill_directory_keeps_each_discovered_agent() {
    let dir = TempDir::new("shared_skill");
    let home = dir.path();
    let path = home.join(".codex/skills/demo/SKILL.md");
    write(&path, "# Demo\n");
    let canonical = fs::canonicalize(&path).unwrap();
    let path = canonical.to_string_lossy().into_owned();
    let hash = crate::agent_skills::skill_tree_hash(&path).unwrap();
    let clients = [client(home, "codex"), client(home, "antigravity-cli")];
    let detected = clients
        .iter()
        .map(|c| DetectedSkill {
            key: hash.clone(),
            client: c.id.clone(),
            name: "demo".into(),
            path: path.clone(),
            description: String::new(),
            enabled: true,
            hash: hash.clone(),
        })
        .collect();
    let mut targets = BTreeMap::new();
    sync_skills_at_home(
        home,
        &clients,
        detected,
        &mut BTreeMap::new(),
        &mut targets,
        &mut AgentToolSyncState::default(),
        &mut HashMap::new(),
        &mut AgentToolImportResult::default(),
        false,
    );
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[&path].len(), 2);
}

#[test]
fn replacing_a_managed_copy_preserves_nested_runtime_files() {
    let dir = TempDir::new("runtime_preserved");
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    write(&src.join("SKILL.md"), "new");
    write(&dst.join("SKILL.md"), "old");
    write(&dst.join("helpers/_queue/live.json"), "keep");
    replace_dir_safely(&src, &dst, true).unwrap();
    assert_eq!(
        fs::read_to_string(dst.join("helpers/_queue/live.json")).unwrap(),
        "keep"
    );
}
