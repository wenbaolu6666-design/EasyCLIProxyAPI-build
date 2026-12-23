use super::*;
use ecpa_agents::{
    validate_agent_config_directories, AgentConfigDirectories, AGENT_CONFIG_DIRECTORIES,
};
use std::cell::{OnceCell, RefCell};
use std::sync::Arc;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ToolOptions {
    config_directories: AgentConfigDirectories,
    executable_overrides: HashMap<String, String>,
}

#[derive(Default)]
struct Request {
    overrides: HashMap<String, String>,
    clients: OnceCell<Result<Vec<AgentToolClient>, String>>,
    files: RefCell<BTreeMap<PathBuf, FileChange>>,
    skill_configs: RefCell<HashMap<PathBuf, Result<Arc<Value>, String>>>,
}

tokio::task_local! {
    static REQUEST: Request;
}

/// RPC handlers run on blocking workers. Limit overrides and cached reads to this call.
/// Share the app's writer lock with agent configuration, including read/modify/write of snapshots.
pub(crate) fn with_tools<T>(
    options: Option<ToolOptions>,
    write: bool,
    run: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let options = options.unwrap_or_default();
    let dirs = validate_agent_config_directories(Some(options.config_directories))?;
    let request = Request {
        overrides: options.executable_overrides,
        ..Default::default()
    };
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    AGENT_CONFIG_DIRECTORIES.sync_scope(dirs, || {
        REQUEST.sync_scope(request, || {
            ecpa_agents::with_tool_discovery(&home, || {
                let _guard = if write {
                    Some(
                        ecpa_core::AGENT_CONFIG_FILE_LOCK
                            .lock()
                            .map_err(|_| "Agent configuration lock unavailable")?,
                    )
                } else {
                    None
                };
                let result = run();
                if let Err(error) = result {
                    let retained = rollback();
                    if retained.is_empty() {
                        return Err(error);
                    }
                    return Err(format!(
                        "{error}. Check files changed outside this operation: {}",
                        retained.join(", ")
                    ));
                }
                result
            })
        })
    })
}

struct FileChange {
    before: Option<Vec<u8>>,
    written: Option<Vec<u8>>,
}

fn file_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Failed to read {}: {e}", path.display())),
    }
}

// Keep the original bytes only in memory. Never restore over a newer edit by another program.
pub(crate) fn observe(path: &Path, bytes: Option<&[u8]>) {
    let _ = REQUEST.try_with(|r| {
        r.files
            .borrow_mut()
            .entry(path.to_owned())
            .or_insert_with(|| FileChange {
                before: bytes.map(<[u8]>::to_vec),
                written: None,
            });
    });
}

pub(crate) fn write_config(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if is_linked_directory(path) {
        return Err(format!(
            "Refusing to replace linked file {}",
            path.display()
        ));
    }
    let current = file_bytes(path)?;
    observe(path, current.as_deref());
    let stale = REQUEST
        .try_with(|r| {
            let files = r.files.borrow();
            let entry = &files[path];
            entry.written.as_ref().or(entry.before.as_ref()) != current.as_ref()
        })
        .unwrap_or(false);
    if stale {
        return Err(format!(
            "{} changed during sync. Refresh before retrying.",
            path.display()
        ));
    }
    if current.as_deref() == Some(bytes) {
        return Ok(());
    }
    ecpa_core::write_bytes_atomically(path, bytes)?;
    let _ = REQUEST.try_with(|r| {
        if let Some(entry) = r.files.borrow_mut().get_mut(path) {
            entry.written = Some(bytes.to_owned());
        }
    });
    if file_bytes(path)?.as_deref() != Some(bytes) {
        return Err(format!(
            "Configuration verification failed: {}",
            path.display()
        ));
    }
    invalidate_config(path);
    Ok(())
}

fn rollback() -> Vec<String> {
    REQUEST.with(|r| {
        let mut retained = Vec::new();
        for (path, image) in r.files.borrow().iter().rev() {
            let Some(last) = &image.written else { continue };
            let safe = matches!(file_bytes(path), Ok(Some(current)) if current == *last);
            if !safe
                || match &image.before {
                    Some(bytes) => ecpa_core::write_bytes_atomically(path, bytes).is_err(),
                    None => fs::remove_file(path).is_err(),
                }
            {
                retained.push(path.display().to_string());
            }
        }
        retained
    })
}

pub(super) fn installed(home: &Path, id: &str) -> bool {
    let explicit = REQUEST
        .try_with(|request| {
            [id, &format!("{id}:app")].into_iter().any(|key| {
                request.overrides.get(key).is_some_and(|v| {
                    let path = Path::new(v.trim());
                    path.is_absolute()
                        && (path.is_file()
                            || (cfg!(target_os = "macos")
                                && path.extension().is_some_and(|ext| ext == "app")
                                && path.is_dir()))
                })
            })
        })
        .unwrap_or(false);
    explicit || ecpa_agents::agent_tool_installed(home, id)
}

pub(super) fn detect_agent_tool_clients() -> Result<Vec<AgentToolClient>, String> {
    REQUEST
        .try_with(|r| r.clients.get_or_init(probe_clients).clone())
        .unwrap_or_else(|_| probe_clients())
}

pub(super) fn skill_config(path: &Path, codex: bool) -> Result<Arc<Value>, String> {
    let load = || -> Result<Arc<Value>, String> {
        let doc = if codex {
            let text = read_optional_text(path)?;
            let parsed: toml::Value = toml::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|_| "Corrupt Codex config.toml")?;
            serde_json::to_value(parsed).map_err(|e| e.to_string())?
        } else {
            read_json_value(path)?
        };
        Ok(Arc::new(doc))
    };
    REQUEST
        .try_with(|r| {
            r.skill_configs
                .borrow_mut()
                .entry(path.to_owned())
                .or_insert_with(load)
                .clone()
        })
        .unwrap_or_else(|_| load())
}

pub(super) fn invalidate_config(path: &Path) {
    let _ = REQUEST.try_with(|r| r.skill_configs.borrow_mut().remove(path));
}
