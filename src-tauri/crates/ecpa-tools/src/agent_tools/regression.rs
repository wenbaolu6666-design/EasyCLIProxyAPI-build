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

#[test]
fn writer_rolls_back_partial_writes_and_never_overwrites_concurrent_edits() {
    let temp = TempDir::new("rollback");
    let a = temp.path().join("first.json");
    let b = temp.path().join("second.json");
    write(&a, "unchanged");
    write(&b, "before");
    let err = with_tools(None, true, || {
        let _ = read_optional_text(&a)?;
        let _ = read_optional_text(&b)?;
        write_config(&a, b"updated")?;
        write(&b, "external");
        write_config(&b, b"must not win")
    })
    .unwrap_err();
    assert!(err.contains("changed during sync"));
    assert_eq!(fs::read_to_string(a).unwrap(), "unchanged");
    assert_eq!(fs::read_to_string(b).unwrap(), "external");
}

#[test]
fn detection_uses_real_overrides_and_honors_config_directory_scope() {
    let temp = crate::test_support::TempHomeGuard::new("detected");
    let home = temp.home();
    let dir = home.join("custom-codex");
    let config = dir.join("config.toml");
    let exe = home.join("tools/codex.exe");
    write(&exe, "fixture only");
    write(&config, "[mcp_servers.test]\ncommand='tool'\n");
    let options = serde_json::from_value(json!({
        "configDirectories": { "codex":dir },
        "executableOverrides": { "codex":exe }
    }))
    .unwrap();
    let result = detect_agent_tools_command(Some(options)).unwrap();
    let found = result
        .mcp_servers
        .iter()
        .find(|item| item.client == "codex")
        .unwrap();
    assert_eq!(found.server.name, "test");
    assert_eq!(Path::new(&found.config_path), config);
    assert!(!home.join(".codex/config.toml").exists());
    assert!(detect_agent_tools_command(None)
        .unwrap()
        .clients
        .iter()
        .all(|c| c.id != "codex"));
}

#[test]
fn repeated_detect_preserves_all_shared_skill_bindings() {
    let temp = crate::test_support::TempHomeGuard::new("shared_search");
    let home = temp.home();
    let path = home.join(".agents/skills/shared/SKILL.md");
    write(&path, "# Shared");
    let path = fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let exe = home.join("tools/fixture.exe");
    write(&exe, "not launched");
    write(&home.join(".gemini/config/mcp_config.json"), "{}");
    write(&home.join(".codex/config.toml"), "model = 'local'\n");
    let mut state = AgentToolSyncState::default();
    let mut states = BTreeMap::new();
    let mut targets = BTreeMap::new();
    for pass in 0..2 {
        let options = serde_json::from_value(json!({
            "executableOverrides":{"codex":exe, "antigravity-cli":exe}
        }))
        .unwrap();
        let detection = detect_agent_tools_command(Some(options)).unwrap();
        let mut report = AgentToolImportResult::default();
        sync_skills_at_home(
            home,
            &detection.clients,
            detection.skills,
            &mut states,
            &mut targets,
            &mut state,
            &mut HashMap::new(),
            &mut report,
            false,
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(report.conflicts.is_empty());
        assert_eq!(targets[&path].len(), 2);
        if pass > 0 {
            assert_eq!(report.updated, 0);
        }
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "# Shared");
    assert!(!home.join(".codex/skills/shared").exists());
    assert!(!home.join(".gemini/config/skills/shared").exists());
}

#[test]
fn concurrent_edits_in_two_agents_require_explicit_resolution() {
    let temp = TempDir::new("conflicts");
    let home = temp.path();
    let ids = ["codex", "zcode"];
    let a = client_config_path(home, "codex").unwrap();
    let b = client_config_path(home, "zcode").unwrap();
    let path = home.join("center.json");
    write(&a, "[mcp_servers.dev]\ncommand='original'\n");
    write(&b, r#"{"mcp":{"servers":{"dev":{"command":"original"}}}}"#);
    let (mut servers, mut state) = (Vec::new(), AgentToolSyncState::default());
    sync(home, &ids, &mut servers, &mut state);
    write(&a, "[mcp_servers.dev]\ncommand='a'\n");
    write(&b, r#"{"mcp":{"servers":{"dev":{"command":"b"}}}}"#);
    let report = sync(home, &ids, &mut servers, &mut state);
    assert_eq!(report.conflicts.len(), 2);
    assert_eq!(servers[0].command.as_deref(), Some("original"));
    assert_eq!(
        parse_mcp_file("codex", &a).unwrap()[0].command.as_deref(),
        Some("a")
    );
    assert_eq!(
        parse_mcp_file("zcode", &b).unwrap()[0].command.as_deref(),
        Some("b")
    );
    write_servers_to_path(&path, &servers).unwrap();
    let id = servers[0].id.clone();
    resolve_mcp_conflict_at_home(home, &path, &mut state, &id, "codex", "agent").unwrap();
    resolve_mcp_conflict_at_home(home, &path, &mut state, &id, "zcode", "center").unwrap();
    let mut servers = read_servers_from_path(&path).unwrap();
    assert_eq!(servers[0].command.as_deref(), Some("a"));
    assert_eq!(
        parse_mcp_file("zcode", &b).unwrap()[0].command.as_deref(),
        Some("a")
    );
    assert_eq!(sync(home, &ids, &mut servers, &mut state).updated, 0);
}

#[test]
fn malformed_config_or_missing_skill_document_cannot_replace_valid_data() {
    let temp = TempDir::new("malformed");
    let home = temp.path();
    let config = home.join("config.json");
    write(&config, r#"{"mcp":{"servers":"wrong"}}"#);
    assert!(parse_mcp_file("zcode", &config).is_err());
    let old = home.join("original");
    let incomplete = home.join("copy");
    write(&old.join("SKILL.md"), "preserve");
    write(&incomplete.join("script.txt"), "no document");
    assert!(replace_dir_safely(&incomplete, &old, false).is_err());
    assert_eq!(
        fs::read_to_string(old.join("SKILL.md")).unwrap(),
        "preserve"
    );
}

#[test]
fn toggling_one_skill_never_edits_a_global_name_rule() {
    let temp = TempDir::new("codex_rule");
    let home = temp.path();
    let config = home.join(".codex/config.toml");
    let path = home.join(".codex/skills/writing/SKILL.md");
    write(&path, "---\nname: real-name\n---\n# Body");
    write(
        &config,
        "[[skills.config]]\nname = 'real-name'\nenabled = false\n",
    );
    let path = fs::canonicalize(path).unwrap();
    let skill_name = skill_selector_name(&path, "writing");
    assert_eq!(skill_name, "real-name");
    let enabled = || {
        agent_skill_enabled_at_home(
            home,
            "codex",
            &path.to_string_lossy(),
            &skill_name,
            "writing",
        )
        .unwrap()
    };
    assert!(!enabled());
    sync_codex_skill_enabled(&config, &path, &skill_name, true).unwrap();
    assert!(enabled());
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.contains("name = 'real-name'\nenabled = false"));
    write(
        &config,
        &(text + "\n[[skills.config]]\nname='real-name'\nenabled=false\n"),
    );
    assert!(!enabled());
    sync_codex_skill_enabled(&config, &path, &skill_name, true).unwrap();
    assert!(enabled());
    sync_codex_skill_enabled(&config, &path, &skill_name, false).unwrap();
    assert!(!enabled());
    let parsed: toml::Value = toml::from_str(&fs::read_to_string(config).unwrap()).unwrap();
    assert_eq!(parsed["skills"]["config"].as_array().unwrap().len(), 4);
}

#[test]
fn different_agents_can_toggle_and_edit_in_the_same_pass() {
    let temp = TempDir::new("toggle_plus_edit");
    let home = temp.path();
    let ids = ["codex", "zcode"];
    let a = client_config_path(home, "codex").unwrap();
    let b = client_config_path(home, "zcode").unwrap();
    write(&a, "[mcp_servers.dev]\ncommand='before'\n");
    write(&b, r#"{"mcp":{"servers":{"dev":{"command":"before"}}}}"#);
    let (mut servers, mut state) = (Vec::new(), AgentToolSyncState::default());
    sync(home, &ids, &mut servers, &mut state);
    write(&a, "[mcp_servers.dev]\ncommand='after'\n");
    write(
        &b,
        r#"{"mcp":{"servers":{"dev":{"command":"before","enabled":false}}}}"#,
    );
    let result = sync(home, &ids, &mut servers, &mut state);
    assert!(result.conflicts.is_empty());
    let actual = parse_mcp_file("zcode", &b).unwrap().remove(0);
    assert!(!actual.enabled);
    assert_eq!(actual.command.as_deref(), Some("after"));
    assert_eq!(sync(home, &ids, &mut servers, &mut state).updated, 0);
    assert_eq!(servers[0].command.as_deref(), Some("after"));
    assert!(servers[0].clients["codex"]);
    assert!(!servers[0].clients["zcode"]);
}

#[test]
fn stale_conflict_action_cannot_overwrite_newer_agent_edits() {
    let temp = crate::test_support::TempHomeGuard::new("conflict_revision");
    let home = temp.home();
    let config = client_config_path(home, "codex").unwrap();
    let center = home.join("catalog.json");
    let exe = home.join("bin/codex.exe");
    write(&exe, "fixture");
    write(&config, "[mcp_servers.dev]\ncommand='original'\n");
    let (mut servers, mut state) = (Vec::new(), AgentToolSyncState::default());
    sync(home, &["codex"], &mut servers, &mut state);
    servers[0].command = Some("edit in ECPA".into());
    write(&config, "[mcp_servers.dev]\ncommand='edited'\n");
    let report = sync(home, &["codex"], &mut servers, &mut state);
    let conflict = &report.conflict_items[0];
    write_servers_to_path(&center, &servers).unwrap();
    write(&config, "[mcp_servers.dev]\ncommand='edited-again'\n");
    let opts = serde_json::from_value(json!({"executableOverrides":{"codex":exe}})).unwrap();
    let err = with_tools(Some(opts), true, || {
        resolve_mcp_conflict_with_sync(&center, &conflict.id, "codex", "center", &conflict.revision)
    })
    .unwrap_err();
    assert!(err.contains("再次变化"), "{err}");
    assert!(fs::read_to_string(config).unwrap().contains("edited-again"));
    assert_eq!(read_servers_from_path(&center).unwrap(), servers);
}
