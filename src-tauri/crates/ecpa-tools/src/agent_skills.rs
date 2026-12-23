use crate::{
    cmp_ignore_case, deduplicate_with, home_directory, read_openclaw_config, slugify,
    validate_openclaw_entry_name, write_openclaw_config,
};
use ecpa_core::{
    core_base_dir, ensure_json_object_entry, executable_dir, openclaw_agent_config_path,
};
use ecpa_runtime::sha256_bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) path: String,
    pub(crate) root: String,
    pub(crate) source: String,
    pub(crate) enabled: bool,
    pub(crate) file_count: usize,
    #[serde(default)]
    pub(crate) clients: BTreeMap<String, bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillDetail {
    pub(crate) entry: SkillEntry,
    pub(crate) body: String,
}

const MAX_SKILLS_LIMIT: usize = 500;
const MAX_SCAN_DEPTH: usize = 4;
const MAX_DETAIL_BODY_BYTES: usize = 512 * 1024;
const MAX_FALLBACK_DESC_CHARS: usize = 240;

fn candidate_roots() -> Vec<(PathBuf, &'static str)> {
    let mut roots = Vec::new();
    if let Some(h) = home_directory() {
        roots.push((h.join(".openclaw/skills"), "openclaw"));
        roots.push((h.join(".openclaw/plugin-skills"), "openclaw"));
        if let Ok(entries) = fs::read_dir(h.join(".openclaw/agents")) {
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| {
                    e.file_type()
                        .is_ok_and(|ft| ft.is_dir() && !ft.is_symlink())
                })
                .map(|e| e.path())
                .collect();
            dirs.sort();
            roots.extend(
                dirs.into_iter()
                    .map(|d| (d.join("agent/workshop-skills"), "workshop")),
            );
        }
        roots.push((h.join("skills"), "project"));
        roots.push((h.join(".agents/skills"), "project"));
        for client in [
            "codex",
            "claude-code",
            "opencode",
            "gemini-cli",
            "antigravity-cli",
            "zcode",
        ] {
            for path in crate::agent_tools::client_skill_roots(&h, client) {
                roots.push((path, "project"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push((cwd.join("skills"), "project"));
        roots.push((cwd.join(".agents/skills"), "project"));
    }
    if let Ok(dir) = executable_dir() {
        roots.push((dir.join("skills"), "custom"));
    }
    roots
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn split_frontmatter(body: &str) -> Option<(&str, &str)> {
    let first_end = body.find('\n').map_or(body.len(), |i| i + 1);
    if body[..first_end].trim() != "---" {
        return None;
    }
    let mut offset = first_end;
    while offset < body.len() {
        let line_end = body[offset..]
            .find('\n')
            .map_or(body.len(), |i| offset + i + 1);
        if body[offset..line_end].trim() == "---" {
            return Some((&body[first_end..offset], &body[line_end..]));
        }
        offset = line_end;
    }
    None
}

pub(crate) fn parse_frontmatter(body: &str) -> (Option<String>, Option<String>) {
    let Some((fm, _)) = split_frontmatter(body) else {
        return (None, None);
    };
    let (mut name, mut description) = (None, None);
    for line in fm.lines().filter(|l| !l.starts_with([' ', '\t'])) {
        if let Some(val) = line.strip_prefix("name:") {
            name.get_or_insert_with(|| unquote(val));
        } else if let Some(val) = line.strip_prefix("description:") {
            description.get_or_insert_with(|| unquote(val));
        }
    }
    (name, description)
}

fn fallback_description(body: &str) -> String {
    split_frontmatter(body)
        .map_or(body, |(_, rest)| rest)
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '*', '-', ' ']).trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(MAX_FALLBACK_DESC_CHARS).collect())
        .unwrap_or_default()
}

fn extract_name_and_desc(dir_name: &str, body: &str) -> (String, String) {
    let (fm_name, fm_desc) = parse_frontmatter(body);
    (
        fm_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| dir_name.to_string()),
        fm_desc
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| fallback_description(body)),
    )
}

pub(crate) fn should_skip_skill_tree_dir(name: &std::ffi::OsStr) -> bool {
    let text = name.to_string_lossy();
    if text.starts_with(".ecpa-tmp-") || text.starts_with(".ecpa-bak-") {
        return true;
    }
    matches!(
        name.to_str(),
        Some(
            ".git"
                | "__pycache__"
                | "_queue"
                | "_quarantine"
                | "node_modules"
                | ".venv"
                | "venv"
                | ".mypy_cache"
                | ".pytest_cache"
                | ".ruff_cache"
                | ".cache"
                | ".next"
                | "dist"
                | "target"
        )
    )
}

fn count_skill_files(dir: &Path, depth: usize) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            Some((e, ft))
        })
        .map(|(e, ft)| {
            if ft.is_dir() && !ft.is_symlink() && depth < MAX_SCAN_DEPTH {
                if should_skip_skill_tree_dir(&e.file_name()) {
                    0
                } else {
                    count_skill_files(&e.path(), depth + 1)
                }
            } else if ft.is_file() && !(depth == 0 && e.file_name() == "SKILL.md") {
                1
            } else {
                0
            }
        })
        .sum()
}

fn skill_slug(dir_name: &str) -> String {
    let slug = slugify(dir_name);
    if slug.is_empty() {
        "skill".into()
    } else {
        slug
    }
}

/// Single-pass walk: reads each directory at most once, discovering skills up to `MAX_SCAN_DEPTH`
/// while simultaneously accumulating subtree file counts up to 4 levels deep per skill.
#[allow(clippy::too_many_arguments)]
fn walk_skill_root(
    dir: &Path,
    depth: usize,
    count_depth: usize,
    root_str: &str,
    source: &str,
    existing_ids: &mut HashSet<String>,
    out: &mut Vec<SkillEntry>,
    limit: usize,
) -> [usize; MAX_SCAN_DEPTH + 1] {
    let Ok(entries) = fs::read_dir(dir) else {
        return [0; MAX_SCAN_DEPTH + 1];
    };
    let (mut has_skill_md, mut direct_other, mut subdirs) = (false, 0usize, Vec::new());
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            if !should_skip_skill_tree_dir(&entry.file_name()) {
                subdirs.push(entry.path());
            }
        } else if entry.file_name() == "SKILL.md" && ft.is_file() {
            has_skill_md = true;
        } else if ft.is_file() {
            direct_other += 1;
        }
    }
    subdirs.sort();

    let mut entry_idx = None;
    let mut sub_count = count_depth.saturating_sub(1);
    if depth > 0 && depth <= MAX_SCAN_DEPTH && has_skill_md && out.len() < limit {
        let skill_md = dir.join("SKILL.md");
        let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("skill");
        let id = deduplicate_with(&skill_slug(dir_name), |c| existing_ids.contains(c));
        existing_ids.insert(id.clone());
        let body = fs::read_to_string(&skill_md).unwrap_or_default();
        let (name, description) = extract_name_and_desc(dir_name, &body);
        entry_idx = Some(out.len());
        out.push(SkillEntry {
            id,
            name,
            description,
            path: fs::canonicalize(&skill_md)
                .unwrap_or(skill_md)
                .to_string_lossy()
                .into_owned(),
            root: root_str.into(),
            source: source.into(),
            enabled: true,
            file_count: 0,
            clients: BTreeMap::new(),
        });
        sub_count = MAX_SCAN_DEPTH;
    }

    let mut by_dist = [0usize; MAX_SCAN_DEPTH + 1];
    by_dist[0] = direct_other + usize::from(has_skill_md);
    if (depth < MAX_SCAN_DEPTH && out.len() < limit) || sub_count > 0 {
        for subdir in subdirs {
            let child = walk_skill_root(
                &subdir,
                depth + 1,
                sub_count,
                root_str,
                source,
                existing_ids,
                out,
                limit,
            );
            for d in 0..MAX_SCAN_DEPTH {
                by_dist[d + 1] += child[d];
            }
        }
    }
    if let Some(idx) = entry_idx {
        out[idx].file_count = direct_other + by_dist[1..].iter().sum::<usize>();
    }
    by_dist
}

pub(crate) fn scan_root(root: &Path, source: &str, out: &mut Vec<SkillEntry>, limit: usize) {
    if !root.is_dir() || out.len() >= limit {
        return;
    }
    let mut existing_ids: HashSet<String> = out.iter().map(|e| e.id.clone()).collect();
    walk_skill_root(
        root,
        0,
        0,
        &root.to_string_lossy(),
        source,
        &mut existing_ids,
        out,
        limit,
    );
}

pub(crate) fn load_skill_states() -> Result<BTreeMap<String, bool>, String> {
    let path = core_base_dir()?.join("skill-states.json");
    match fs::read(&path) {
        Ok(content) => {
            crate::agent_tools::observe(&path, Some(&content));
            serde_json::from_slice(&content)
                .map_err(|e| format!("Failed to parse skill states: {e}"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            crate::agent_tools::observe(&path, None);
            Ok(BTreeMap::new())
        }
        Err(e) => Err(format!("Failed to read skill states: {e}")),
    }
}

pub(crate) fn write_skill_states(states: &BTreeMap<String, bool>) -> Result<(), String> {
    let content = serde_json::to_vec_pretty(states).map_err(|e| e.to_string())?;
    crate::agent_tools::write_config(&core_base_dir()?.join("skill-states.json"), &content)
}

pub(crate) fn load_skill_client_targets() -> Result<BTreeMap<String, BTreeMap<String, bool>>, String>
{
    let path = core_base_dir()?.join("skill-clients.json");
    match fs::read(&path) {
        Ok(content) => {
            crate::agent_tools::observe(&path, Some(&content));
            serde_json::from_slice(&content)
                .map_err(|e| format!("Failed to parse skill clients: {e}"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            crate::agent_tools::observe(&path, None);
            Ok(BTreeMap::new())
        }
        Err(e) => Err(format!("Failed to read skill clients: {e}")),
    }
}

pub(crate) fn write_skill_client_targets(
    states: &BTreeMap<String, BTreeMap<String, bool>>,
) -> Result<(), String> {
    let content = serde_json::to_vec_pretty(states).map_err(|e| e.to_string())?;
    crate::agent_tools::write_config(&core_base_dir()?.join("skill-clients.json"), &content)
}

pub(crate) fn skill_content_hash(path: &str) -> Option<String> {
    fs::read(path).ok().map(|bytes| sha256_bytes(&bytes))
}

fn collect_skill_tree_hashes(
    dir: &Path,
    root: &Path,
    files: &mut Vec<(String, String)>,
    depth: usize,
) -> std::io::Result<()> {
    if depth > 16 {
        return Ok(());
    }
    let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        if name.to_str() == Some(".ecpa-managed") {
            continue;
        }
        let path = entry.path();
        let file_type = entry.file_type()?;
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if file_type.is_dir() && !file_type.is_symlink() {
            if should_skip_skill_tree_dir(&name) {
                continue;
            }
            collect_skill_tree_hashes(&path, root, files, depth + 1)?;
        } else if file_type.is_symlink() && path.is_dir() {
            if should_skip_skill_tree_dir(&name) {
                continue;
            }
            files.push((
                relative,
                sha256_bytes(&fs::read_link(&path)?.to_string_lossy().as_bytes()),
            ));
        } else if path.is_file() {
            files.push((relative, sha256_bytes(&fs::read(&path)?)));
        }
    }
    Ok(())
}

fn skill_tree_cache_key(dir: &Path) -> String {
    let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let raw = canon.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(raw.as_ref());
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn invalidate_skill_hash_cache(cache: &mut HashMap<String, String>, dir: &Path) {
    cache.remove(&skill_tree_cache_key(dir));
}

pub(crate) fn skill_tree_hash_cached(
    path: &str,
    cache: &mut HashMap<String, String>,
) -> Option<String> {
    let file = Path::new(path);
    if file.file_name()?.to_str()? != "SKILL.md" {
        return None;
    }
    let dir = file.parent()?;
    let key = skill_tree_cache_key(dir);
    if let Some(cached) = cache.get(&key) {
        return Some(cached.clone());
    }
    let mut files = Vec::new();
    collect_skill_tree_hashes(dir, dir, &mut files, 0).ok()?;
    let hash = sha256_bytes(&serde_json::to_vec(&files).ok()?);
    cache.insert(key, hash.clone());
    Some(hash)
}

pub(crate) fn skill_tree_hash(path: &str) -> Option<String> {
    let mut cache = HashMap::new();
    skill_tree_hash_cached(path, &mut cache)
}

fn find_matching_root(
    canonical_path: &Path,
    roots: &[(PathBuf, &'static str)],
) -> Option<(PathBuf, &'static str)> {
    roots.iter().find_map(|(candidate, source)| {
        let canon = fs::canonicalize(candidate).ok()?;
        (canonical_path.starts_with(&canon) && canonical_path.parent() != Some(canon.as_path()))
            .then_some((canon, *source))
    })
}

pub(crate) fn resolve_skill_file(path: &str) -> Result<(PathBuf, PathBuf, String), String> {
    let canonical =
        fs::canonicalize(path).map_err(|e| format!("Failed to canonicalize path '{path}': {e}"))?;
    if canonical.file_name().and_then(|n| n.to_str()) != Some("SKILL.md") || !canonical.is_file() {
        return Err("Target file must be named SKILL.md".into());
    }
    let (root, source) = find_matching_root(&canonical, &candidate_roots()).ok_or_else(|| {
        format!(
            "Path '{}' is not inside any known skill root",
            canonical.display()
        )
    })?;
    Ok((canonical, root, source.to_string()))
}

fn read_skill_body_bounded(path: &Path) -> Result<String, String> {
    let mut buf = Vec::new();
    fs::File::open(path)
        .map_err(|e| format!("Failed to open skill file: {e}"))?
        .take((MAX_DETAIL_BODY_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed to read skill file: {e}"))?;
    let truncated = buf.len() > MAX_DETAIL_BODY_BYTES;
    if truncated {
        buf.truncate(MAX_DETAIL_BODY_BYTES);
    }
    let mut body = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) => {
            let len = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(len);
            String::from_utf8(bytes).map_err(|err| err.to_string())?
        }
    };
    if truncated {
        body.push_str("\n\n… (truncated)");
    }
    Ok(body)
}

fn build_entry_from_body(
    canonical_file: &Path,
    root: &Path,
    source: &str,
    enabled: bool,
    body: &str,
) -> Result<SkillEntry, String> {
    let skill_dir = canonical_file
        .parent()
        .ok_or("Failed to get skill directory")?;
    let dir_name = skill_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("skill");
    let (name, description) = extract_name_and_desc(dir_name, body);
    Ok(SkillEntry {
        id: skill_slug(dir_name),
        name,
        description,
        enabled,
        path: canonical_file.to_string_lossy().into_owned(),
        root: root.to_string_lossy().into_owned(),
        source: source.into(),
        file_count: count_skill_files(skill_dir, 0),
        clients: BTreeMap::new(),
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_skills(
    options: Option<crate::agent_tools::ToolOptions>,
) -> Result<Vec<SkillEntry>, String> {
    crate::agent_tools::with_tools(options, false, || {
        let (mut entries, mut seen_roots) = (Vec::new(), HashSet::new());
        for (root, source) in candidate_roots() {
            if let Some(canon) = root
                .is_dir()
                .then(|| fs::canonicalize(&root).ok())
                .flatten()
            {
                if seen_roots.insert(canon.clone()) {
                    let per_root_limit = entries.len() + MAX_SKILLS_LIMIT;
                    scan_root(&canon, source, &mut entries, per_root_limit);
                }
            }
        }
        let states = load_skill_states()?;
        let client_targets = load_skill_client_targets()?;
        // Only compare complete trees for duplicate documents. Prefer the actual center path
        // so an edit never targets a discovered copy simply because it was listed first.
        let mut counts = HashMap::new();
        let mut docs = Vec::with_capacity(entries.len());
        for entry in &entries {
            let folder = Path::new(&entry.path)
                .parent()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_owned();
            let key = (
                folder,
                skill_content_hash(&entry.path).unwrap_or_else(|| entry.path.clone()),
            );
            *counts.entry(key.clone()).or_insert(0usize) += 1;
            docs.push(key);
        }
        let mut seen = HashSet::new();
        let mut cache = HashMap::new();
        let mut rows: Vec<_> = entries.into_iter().zip(docs).collect();
        rows.sort_by_key(|(entry, _)| !client_targets.contains_key(&entry.path));
        let mut entries = Vec::new();
        for (mut entry, key) in rows {
            if counts[&key] > 1 {
                let hash = skill_tree_hash_cached(&entry.path, &mut cache)
                    .unwrap_or_else(|| entry.path.clone());
                if !seen.insert((key.0, hash)) {
                    continue;
                }
            }
            if let Some(&enabled) = states.get(&entry.path) {
                entry.enabled = enabled;
            }
            if let Some(clients) = client_targets.get(&entry.path) {
                entry.clients = clients.clone();
            }
            entries.push(entry);
        }
        entries.sort_by(|a, b| cmp_ignore_case(&a.name, &b.name));
        Ok(entries)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_skill_detail(
    path: String,
    options: Option<crate::agent_tools::ToolOptions>,
) -> Result<SkillDetail, String> {
    crate::agent_tools::with_tools(options, false, || {
        let (canonical, root, source) = resolve_skill_file(&path)?;
        let enabled = load_skill_states()?
            .get(canonical.to_string_lossy().as_ref())
            .copied()
            .unwrap_or(true);
        let body = read_skill_body_bounded(&canonical)?;
        let mut entry = build_entry_from_body(&canonical, &root, &source, enabled, &body)?;
        if let Some(clients) =
            load_skill_client_targets()?.get(canonical.to_string_lossy().as_ref())
        {
            entry.clients = clients.clone();
        }
        Ok(SkillDetail { entry, body })
    })
}

pub(crate) fn sync_skill_enabled_to_openclaw_at_path(
    skill_name: &str,
    enabled: bool,
    config_path: &Path,
) -> Result<(), String> {
    let sanitized = validate_openclaw_entry_name(skill_name, "Skill")?;
    let mut root = read_openclaw_config(config_path)?;
    let entries =
        ensure_json_object_entry(ensure_json_object_entry(&mut root, "skills"), "entries");
    ensure_json_object_entry(entries, sanitized).insert("enabled".into(), Value::Bool(enabled));
    write_openclaw_config(config_path, &root)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_skill_enabled(
    path: String,
    enabled: bool,
    clients: Option<BTreeMap<String, bool>>,
    options: Option<crate::agent_tools::ToolOptions>,
) -> Result<SkillEntry, String> {
    crate::agent_tools::with_tools(options, true, || {
        let (canonical, root, source) = resolve_skill_file(&path)?;
        let body = fs::read_to_string(&canonical)
            .map_err(|e| format!("Failed to read skill file: {e}"))?;
        let mut entry = build_entry_from_body(&canonical, &root, &source, enabled, &body)?;
        let canonical_key = canonical.to_string_lossy().into_owned();
        let mut client_targets = load_skill_client_targets()?;
        let mut states = load_skill_states()?;
        let targets = clients.unwrap_or_else(|| {
            client_targets
                .get(&canonical_key)
                .cloned()
                .unwrap_or_default()
        });
        entry.clients = targets.clone();
        let mut sync_state = crate::agent_tools::load_agent_tool_sync_state()?;
        for (client, client_enabled) in &targets {
            crate::agent_tools::validate_skill_client(client)?;
            crate::agent_tools::preflight_skill_client_sync(
                &canonical,
                client,
                enabled && *client_enabled,
                &sync_state,
            )?;
        }
        if source == "openclaw" && !targets.contains_key("openclaw") {
            let home = home_directory().ok_or("Failed to resolve home directory")?;
            sync_skill_enabled_to_openclaw_at_path(
                &entry.id,
                enabled,
                &openclaw_agent_config_path(&home),
            )?;
        }
        for (client, client_enabled) in &targets {
            crate::agent_tools::sync_skill_for_client_guarded(
                &canonical,
                client,
                enabled && *client_enabled,
                &mut sync_state,
                false,
            )?;
        }
        states.insert(canonical_key.clone(), enabled);
        write_skill_states(&states)?;
        client_targets.insert(canonical_key, targets);
        write_skill_client_targets(&client_targets)?;
        crate::agent_tools::write_agent_tool_sync_state(&sync_state)?;
        Ok(entry)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_skill_client_enabled(
    path: String,
    client: String,
    enabled: bool,
    options: Option<crate::agent_tools::ToolOptions>,
) -> Result<SkillEntry, String> {
    crate::agent_tools::with_tools(options, true, || {
        crate::agent_tools::validate_skill_client(&client)?;
        let (canonical, root, source) = resolve_skill_file(&path)?;
        let body = fs::read_to_string(&canonical)
            .map_err(|e| format!("Failed to read skill file: {e}"))?;
        let global_enabled = load_skill_states()?
            .get(canonical.to_string_lossy().as_ref())
            .copied()
            .unwrap_or(true);
        let mut entry = build_entry_from_body(&canonical, &root, &source, global_enabled, &body)?;
        let canonical_key = canonical.to_string_lossy().into_owned();
        let mut client_targets = load_skill_client_targets()?;
        let mut sync_state = crate::agent_tools::load_agent_tool_sync_state()?;
        crate::agent_tools::sync_skill_for_client_guarded(
            &canonical,
            &client,
            global_enabled && enabled,
            &mut sync_state,
            false,
        )?;
        let targets = client_targets.entry(canonical_key).or_default();
        targets.insert(client, enabled);
        entry.clients = targets.clone();
        write_skill_client_targets(&client_targets)?;
        crate::agent_tools::write_agent_tool_sync_state(&sync_state)?;
        Ok(entry)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn resolve_skill_sync_conflict(
    path: String,
    client: String,
    source: String,
    revision: String,
    options: Option<crate::agent_tools::ToolOptions>,
) -> Result<SkillEntry, String> {
    crate::agent_tools::with_tools(options, true, || {
        let (canonical, root, entry_source) = resolve_skill_file(&path)?;
        let updated_clients = crate::agent_tools::resolve_skill_conflict_with_sync(
            &canonical, &client, &source, &revision,
        )?;
        let global_enabled = load_skill_states()?
            .get(canonical.to_string_lossy().as_ref())
            .copied()
            .unwrap_or(true);
        let body = fs::read_to_string(&canonical)
            .map_err(|e| format!("Failed to read skill file: {e}"))?;
        let mut entry =
            build_entry_from_body(&canonical, &root, &entry_source, global_enabled, &body)?;
        entry.clients = updated_clients;
        Ok(entry)
    })
}

#[cfg(test)]
mod tests;
