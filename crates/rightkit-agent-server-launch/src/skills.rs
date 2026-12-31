//! Filesystem skill discovery and activation used by both session setup and the skill routes.
use axum::http::StatusCode;
use rightkit_agent_skills::{SkillCategory, SkillEffects, SkillLifecycle, SkillManifest};
use std::path::{Path as FsPath, PathBuf};
/// In the folder the product writes: the hash of the text it last wrote for each bundled skill, as
/// `{slug: hash}`. The file also marks the folder as the product's.
pub const BUNDLED_RECORD: &str = ".written.json";

/// A bundled skill the user deleted is kept under this name, which no skill reader opens.
pub const HIDDEN_BUNDLED_SKILL: &str = "SKILL.md.hidden";

/// Write the host's bundled skills ([`crate::host_options::bundled_skills`]) under the state root
/// once per process and return that folder, or `None` when the host bundles none. See
/// [`write_bundled_skills`].
fn bundled_skills_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let bundled = crate::host_options::bundled_skills();
        if bundled.is_empty() {
            return None;
        }
        let root = bundled_skills_root()?;
        let own = users_skills_dirs();
        let written = lock_skill_changes(&own)
            .map_err(|status| status.to_string())
            .and_then(|_changes| {
                write_bundled_skills(&root, &own, bundled).map_err(|error| error.to_string())
            });
        if let Err(error) = written {
            // The texts of the last build, and the user's edits in them, are still there.
            tracing::error!(%error, "the bundled skills were not updated");
        }
        root.is_dir().then_some(root)
    })
    .clone()
}

pub fn bundled_skills_root() -> Option<PathBuf> {
    Some(rightkit_agent_config::state_root()?.join("bundled-skills"))
}

/// Bring `root` to this build's texts. A text there that the last build did not write is the user's:
/// it is first kept in the user's own folder, the first of `own`. A skill the user deleted stays
/// hidden. The caller holds [`lock_skill_changes`].
pub fn write_bundled_skills(
    root: &FsPath,
    own: &[PathBuf],
    bundled: &[crate::host_options::BundledSkill],
) -> std::io::Result<()> {
    let record = root.join(BUNDLED_RECORD);
    let mut written: std::collections::BTreeMap<String, String> = std::fs::read(&record)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let untouched = matches_the_digest_of_earlier_builds(root, bundled);
    for (slug, text) in bundled {
        let dir = root.join(slug);
        if dir.is_symlink() {
            // The user put a folder of their own here.
            continue;
        }
        std::fs::create_dir_all(&dir)?;
        let shown = dir.join("SKILL.md");
        let hidden = dir.join(HIDDEN_BUNDLED_SKILL);
        let deleted = hidden.is_file();
        let by_product = |old: &[u8]| {
            old == text.as_bytes()
                || written.get(*slug) == Some(&rightkit_fs::digest::sha256_bytes(old))
        };
        if let Some(old) = read_if_there(&shown)? {
            if !untouched && !by_product(&old) {
                keep_edited_skill(own, slug, &old, !deleted)?;
            }
            if deleted {
                // A build from before the hidden name wrote it again.
                std::fs::remove_file(&shown)?;
            }
        }
        if let Some(old) = read_if_there(&hidden)?.filter(|old| !by_product(old)) {
            keep_edited_skill(own, slug, &old, false)?;
        }
        // Replaces a link instead of writing into the user's file behind it.
        let path = if deleted { hidden } else { shown };
        if path.is_symlink() || read_if_there(&path)?.as_deref() != Some(text.as_bytes()) {
            rightkit_fs::atomic_write(&path, text.as_bytes()).map_err(std::io::Error::other)?;
        }
        let hash = rightkit_fs::digest::sha256_bytes(text.as_bytes());
        if written.insert(slug.to_string(), hash.clone()) != Some(hash) {
            crate::store_write::write_store_file(&record, &serde_json::to_vec_pretty(&written)?)?;
        }
    }
    match std::fs::remove_file(root.join(".digest")) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn read_if_there(path: &FsPath) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Builds before [`BUNDLED_RECORD`] recorded one digest over all their texts. When the texts on disk
/// still give it, nobody edited one.
fn matches_the_digest_of_earlier_builds(
    root: &FsPath,
    bundled: &[crate::host_options::BundledSkill],
) -> bool {
    use std::hash::{Hash, Hasher};
    let texts: Option<Vec<(&str, String)>> = bundled
        .iter()
        .map(|(slug, _)| {
            let text = std::fs::read_to_string(root.join(slug).join("SKILL.md")).ok()?;
            Some((*slug, text))
        })
        .collect();
    let (Some(texts), Ok(digest)) = (texts, std::fs::read_to_string(root.join(".digest"))) else {
        return false;
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    texts.hash(&mut hasher);
    digest.trim() == format!("{:016x}", hasher.finish())
}

/// Keep a bundled skill's edited text as the user's own skill. One that was not in use, because the
/// user deleted it or has another skill of that name, is kept there under a name no reader opens.
fn keep_edited_skill(
    own: &[PathBuf],
    slug: &str,
    text: &[u8],
    in_use: bool,
) -> std::io::Result<()> {
    let dir = own
        .first()
        .ok_or_else(|| std::io::Error::other("the user has no skills folder"))?;
    std::fs::create_dir_all(dir)?;
    if in_use && find_skill_item(own, slug).is_none() {
        let kept = std::str::from_utf8(text).map(|text| create_skill_file(dir, slug, text));
        if matches!(kept, Ok(Ok(_))) {
            return Ok(());
        }
    }
    let hash = rightkit_fs::digest::sha256_bytes(text);
    let kept = dir.join(format!("{slug}.kept-{}.txt", &hash[..12]));
    crate::store_write::write_store_file(&kept, text)
}

fn skill_fires_at_session_start(
    skill: &SkillItem,
    workspace_root: &str,
    role: Option<&str>,
) -> bool {
    let trigger = skill.trigger.trim();
    if trigger.is_empty() {
        return false;
    }
    let mut ctx = rightkit_agent_skills::trigger::TriggerContext::new();
    ctx.trigger_type = Some("session".to_string());
    ctx.trigger_payload = Some(workspace_root.to_string());
    ctx.set("event", "SessionStart")
        .set("trigger_type", "session")
        .set("workspace_root", workspace_root)
        .set("role", role.unwrap_or(""))
        .set("skill", &skill.slug);
    rightkit_agent_skills::trigger::evaluate_trigger(trigger, &ctx).unwrap_or(false)
}

pub fn find_skill_item(dirs: &[PathBuf], slug: &str) -> Option<(SkillItem, String)> {
    let slug = normalize_skill_slug(slug)?;
    for dir in dirs {
        let file = dir.join(format!("{slug}.md"));
        if file.is_file() {
            if let Some(found) = load_skill_item(&slug, &file, dir, "file") {
                return Some(found);
            }
        }
        let skill_md = dir.join(&slug).join("SKILL.md");
        if skill_md.is_file() {
            if let Some(found) = load_skill_item(&slug, &skill_md, dir, "directory") {
                return Some(found);
            }
        }
    }
    None
}

type KnownSkill = (std::time::SystemTime, u64, Option<(SkillItem, String)>);

static KNOWN_SKILLS: std::sync::Mutex<std::collections::BTreeMap<(PathBuf, String), KnownSkill>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// More skill files than this are read each time.
const MAX_KNOWN_SKILLS: usize = 1024;

/// The skill in `path`, parsed again only when the file changed: every model request lists them all.
pub fn load_skill_item(
    slug: &str,
    path: &FsPath,
    dir: &FsPath,
    kind: &str,
) -> Option<(SkillItem, String)> {
    let metadata = std::fs::metadata(path).ok()?;
    let Ok(changed) = metadata.modified() else {
        return read_skill_item(slug, path, dir, kind);
    };
    let key = (path.to_path_buf(), slug.to_string());
    let known = |skills: &std::collections::BTreeMap<_, KnownSkill>| {
        skills
            .get(&key)
            .filter(|(at, size, _)| *at == changed && *size == metadata.len())
            .map(|(_, _, item)| item.clone())
    };
    let lock = || {
        KNOWN_SKILLS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    };
    if let Some(item) = known(&lock()) {
        return item;
    }
    let item = read_skill_item(slug, path, dir, kind);
    let mut skills = lock();
    if skills.len() < MAX_KNOWN_SKILLS || skills.contains_key(&key) {
        skills.insert(key, (changed, metadata.len(), item.clone()));
    }
    item
}

fn read_skill_item(
    slug: &str,
    path: &FsPath,
    dir: &FsPath,
    kind: &str,
) -> Option<(SkillItem, String)> {
    let content = rightkit_agent_skills::manifest::read_bounded_skill_source(path)?;
    let (
        name,
        description,
        trigger,
        enabled,
        lifecycle,
        version,
        author,
        compatibility,
        platforms,
        required_environment_variables,
        metadata,
        category,
        priority,
        disable_model_invocation,
        tags,
        path_affinity,
        effects,
        valid,
        error,
    ) = match SkillManifest::from_markdown(&content) {
        Ok(manifest) => {
            let validation_error = manifest.validate().err().map(|e| e.to_string());
            (
                manifest.name,
                manifest.description,
                manifest.trigger,
                manifest.enabled,
                manifest.lifecycle,
                manifest.version,
                manifest.author,
                manifest.compatibility,
                manifest.platforms,
                manifest.required_environment_variables,
                manifest.metadata,
                manifest.category,
                manifest.priority,
                manifest.disable_model_invocation,
                manifest.tags,
                manifest.path_affinity,
                manifest.effects,
                validation_error.is_none(),
                validation_error,
            )
        }
        Err(e) if has_frontmatter_marker(&content) => (
            slug.to_string(),
            fallback_skill_description(&content),
            String::new(),
            true,
            SkillLifecycle::Active,
            None,
            None,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            rightkit_agent_skills::manifest::SkillPackageMetadata::default(),
            SkillCategory::Tool,
            100,
            false,
            Vec::new(),
            Vec::new(),
            SkillEffects::default(),
            false,
            Some(e.to_string()),
        ),
        Err(_) => (
            slug.to_string(),
            fallback_skill_description(&content),
            String::new(),
            true,
            SkillLifecycle::Active,
            None,
            None,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            rightkit_agent_skills::manifest::SkillPackageMetadata::default(),
            SkillCategory::Tool,
            100,
            false,
            Vec::new(),
            Vec::new(),
            SkillEffects::default(),
            true,
            None,
        ),
    };
    Some((
        SkillItem {
            slug: slug.to_string(),
            name,
            description,
            trigger,
            enabled,
            lifecycle,
            version,
            author,
            compatibility,
            platforms,
            required_environment_variables,
            metadata,
            category,
            priority,
            disable_model_invocation,
            tags,
            path_affinity,
            effects,
            path: path.to_path_buf(),
            directory: dir.to_path_buf(),
            kind: kind.to_string(),
            valid,
            error,
        },
        content,
    ))
}

pub fn discover_skill_items(dirs: &[PathBuf]) -> Vec<SkillItem> {
    let mut rows = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut paths = entries
            .flatten()
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        paths.sort();
        for path in paths {
            let (slug, skill_path, kind) =
                if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    (stem.to_string(), path.clone(), "file")
                } else if path.is_dir() {
                    let skill_md = path.join("SKILL.md");
                    if !skill_md.is_file() {
                        continue;
                    }
                    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    (name.to_string(), skill_md, "directory")
                } else {
                    continue;
                };
            let Some(slug) = normalize_skill_slug(&slug) else {
                continue;
            };
            if rows.iter().any(|row: &SkillItem| row.slug == slug) {
                continue;
            }
            if let Some((item, _)) = load_skill_item(&slug, &skill_path, dir, kind) {
                rows.push(item);
            }
        }
    }
    rows.sort_by(|a, b| a.slug.cmp(&b.slug));
    rows
}

pub fn managed_skill_dir(dirs: &[PathBuf]) -> Result<PathBuf, StatusCode> {
    dirs.first()
        .cloned()
        .or_else(|| default_skills_dirs().into_iter().next())
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
}

pub fn skill_governance_store_path(dirs: &[PathBuf]) -> Result<PathBuf, StatusCode> {
    Ok(managed_skill_dir(dirs)?.join(format!(
        "{home}-skill-governance.json",
        home = rightkit_agent_config::state_dir_name()
    )))
}

fn skill_effects_summary(effects: &SkillEffects) -> Option<String> {
    let mut parts = Vec::new();
    if !effects.execution_mode.trim().is_empty() {
        parts.push(format!("executionMode={}", effects.execution_mode.trim()));
    }
    if !effects.allowed_tools.is_empty() {
        parts.push(format!("allowedTools={}", effects.allowed_tools.join(",")));
    }
    if !effects.disallowed_tools.is_empty() {
        parts.push(format!(
            "disallowedTools={}",
            effects.disallowed_tools.join(",")
        ));
    }
    if !effects.prompt.trim().is_empty() {
        parts.push(format!(
            "prompt={}",
            effects.prompt.trim().chars().take(240).collect::<String>()
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("; "))
    }
}

pub fn normalize_skill_slug(slug: &str) -> Option<String> {
    let slug = slug.trim();
    if slug.is_empty()
        || slug.contains("..")
        || slug.contains('/')
        || slug.contains('\\')
        || !slug
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return None;
    }
    Some(slug.to_string())
}

pub fn has_frontmatter_marker(content: &str) -> bool {
    let trimmed = content.trim_start_matches(['\n', '\r', ' ']);
    trimmed.starts_with("---") || trimmed.starts_with("+++")
}

fn fallback_skill_description(content: &str) -> String {
    content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.trim_start_matches('#').trim().to_string())
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| format!("Local {} skill", rightkit_agent_config::app_name()))
}

fn skill_prompt_body(content: &str) -> String {
    let trimmed = content.trim_start_matches(['\n', '\r', ' ']);
    for delimiter in ["---", "+++"] {
        let Some(after_open) = trimmed.strip_prefix(delimiter) else {
            continue;
        };
        let Some(open_line_end) = after_open.find('\n') else {
            continue;
        };
        let after_open_line = &after_open[open_line_end + 1..];
        let mut offset = 0;
        for line in after_open_line.split_inclusive('\n') {
            if line.trim_end_matches(['\n', '\r']).trim() == delimiter {
                return after_open_line[offset + line.len()..].trim().to_string();
            }
            offset += line.len();
        }
    }
    content.trim().to_string()
}

fn limit_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out = text.chars().take(max_chars).collect::<String>();
    out.push_str("\n[truncated]");
    out
}

pub fn default_skills_dirs() -> Vec<PathBuf> {
    let mut dirs = users_skills_dirs();
    dirs.extend(bundled_skills_dir());
    dirs
}

/// The skill folders that are the user's own; a skill the user makes or changes goes into the first.
fn users_skills_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(root) = rightkit_agent_config::state_root() {
        dirs.push(root.join("skills"));
    }
    // The shared user folders other agents also read (mcp D32): the user's own, so they are
    // scanned like the host's. A project's `.agents/skills` is never a root here (R13): see
    // `rightkit_agent_skills::discover_project_skill_candidates`.
    if crate::host_options::shared_user_skill_dirs() {
        if let Some(home) = rightkit_agent_config::os_home_dir() {
            dirs.push(rightkit_agent_skills::user_shared_skill_dir(&home));
            // The user's own Claude Code skills folder, read the same way.
            dirs.push(rightkit_agent_skills::user_claude_skill_dir(&home));
        }
    }
    dirs
}

/// Create the skill file `<dir>/<slug>.md`. Any skill already there under that slug, a folder with a
/// `SKILL.md` included, is the user's and answers 409; the same text again is no change.
pub fn create_skill_file(dir: &FsPath, slug: &str, content: &str) -> Result<PathBuf, StatusCode> {
    use rightkit_fs::{AtomicOptions, AtomicWriteOptions, FsError, ReplaceMode};
    refuse_oversized_skill(content)?;
    refuse_skill_folder(dir, slug)?;
    let path = dir.join(format!("{slug}.md"));
    let mut options: AtomicWriteOptions = AtomicOptions::default().into();
    options.replace = ReplaceMode::NoReplace;
    let created = rightkit_fs::atomic_write_with_options(&path, options, |file| {
        std::io::Write::write_all(file, content.as_bytes())
    });
    match created {
        Ok(()) => Ok(path),
        Err(FsError::AlreadyExists(_)) => {
            let existing = rightkit_agent_skills::manifest::read_bounded_skill_source(&path);
            (existing.as_deref() == Some(content))
                .then_some(path)
                .ok_or(StatusCode::CONFLICT)
        }
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// A longer text would be written and then never read again: no request could show, change or delete it.
pub fn refuse_oversized_skill(content: &str) -> Result<(), StatusCode> {
    if content.len() > rightkit_agent_skills::registry_install::MAX_SKILL_SOURCE_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(())
}

/// `<dir>/<slug>/SKILL.md` would be hidden by a `<dir>/<slug>.md` beside it.
pub fn refuse_skill_folder(dir: &FsPath, slug: &str) -> Result<(), StatusCode> {
    match dir.join(slug).join("SKILL.md").symlink_metadata() {
        Ok(_) => Err(StatusCode::CONFLICT),
        Err(_) => Ok(()),
    }
}

/// Create, change and delete skills and their governance store one request at a time, across the
/// host's processes. Not reentrant: a handler takes it once, before it reads what it will change.
pub fn lock_skill_changes(dirs: &[PathBuf]) -> Result<rightkit_fs::lock::FileLock, StatusCode> {
    let path = skill_governance_store_path(dirs)?;
    crate::store_write::lock_store(&path, "skills").map_err(|error| {
        tracing::error!(%error, "skill request refused");
        StatusCode::INTERNAL_SERVER_ERROR
    })
}

#[derive(Clone)]
pub struct SkillItem {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub trigger: String,
    pub enabled: bool,
    pub lifecycle: SkillLifecycle,
    pub version: Option<String>,
    pub author: Option<String>,
    pub compatibility: Vec<String>,
    pub platforms: Vec<String>,
    pub required_environment_variables: Vec<String>,
    pub metadata: rightkit_agent_skills::manifest::SkillPackageMetadata,
    pub category: SkillCategory,
    pub priority: i32,
    pub disable_model_invocation: bool,
    pub tags: Vec<String>,
    pub path_affinity: Vec<String>,
    pub effects: SkillEffects,
    pub path: PathBuf,
    pub directory: PathBuf,
    pub kind: String,
    pub valid: bool,
    pub error: Option<String>,
}

/// Collapse whitespace to a single line and cap at 240 chars so one skill cannot bloat the catalog.
fn catalog_one_line(s: &str) -> String {
    one_line_of(s, 240)
}

fn one_line_of(s: &str, max: usize) -> String {
    let mut out = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.chars().count() > max {
        out = out.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
    }
    out
}

/// `short_system`: characters of a skill's description the catalog shows. `invoke_skill`
/// returns the whole of it with the instructions.
const SHORT_DESCRIPTION_CHARS: usize = 90;

/// `short_system`: one catalog line, enough to know when to look the skill up. The tools it
/// may use and that the model may call it are what `invoke_skill` enforces, not something to know
/// beforehand; a trigger the author wrote stays.
fn short_catalog_line(slug: &str, description: &str, trigger: &str) -> String {
    let mut line = format!(
        "\n- {slug}: {}",
        one_line_of(description, SHORT_DESCRIPTION_CHARS)
    );
    if !trigger.trim().is_empty() {
        line.push_str(&format!(" (trigger: {})", catalog_one_line(trigger)));
    }
    line
}

pub fn skill_runtime_context_with_behavioral(
    dirs: &[PathBuf],
    workspace_root: &str,
    role: Option<&str>,
    active_skills: Option<&[String]>,
) -> Option<String> {
    let skills = discover_skill_items(dirs)
        .into_iter()
        .filter(|skill| skill.enabled && skill.lifecycle == SkillLifecycle::Active && skill.valid)
        .collect::<Vec<_>>();
    if skills.is_empty() {
        return None;
    }

    let behavioral = skills
        .iter()
        .filter(|skill| {
            if skill.category != SkillCategory::Behavioral {
                return false;
            }
            active_skills
                .map(|active| active.iter().any(|slug| slug == &skill.slug))
                .unwrap_or(true)
        })
        .collect::<Vec<_>>();
    let invocable = skills
        .iter()
        .filter(|skill| skill.category == SkillCategory::Tool && !skill.disable_model_invocation)
        .collect::<Vec<_>>();

    let small = crate::harness_options::small_prompt();
    let behavioral: Vec<_> = behavioral
        .into_iter()
        // `small_prompt`: the constant rules already say what the baseline skill says.
        .filter(|skill| !(small && skill.slug.ends_with("baseline-behavior")))
        .collect();
    let mut sections = Vec::new();
    if small && !invocable.is_empty() {
        let names: Vec<_> = invocable
            .iter()
            .take(40)
            .map(|skill| skill.slug.as_str())
            .collect();
        sections.push(format!(
            "Local skills; `invoke_skill` with the name returns the instructions: {}.",
            names.join(", ")
        ));
    }
    if !behavioral.is_empty() {
        let mut ordered = behavioral;
        ordered.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| a.slug.cmp(&b.slug))
        });
        let mut section = String::from(
            "Active behavioral skill instructions. Apply these prompt-level guidelines additively, in the order shown; project-specific instructions may add stricter rules but should not erase them.",
        );
        for skill in ordered.into_iter().take(8) {
            let Some(raw) = rightkit_agent_skills::manifest::read_bounded_skill_source(&skill.path)
            else {
                continue;
            };
            let body = skill_prompt_body(&raw);
            let prompt = if body.trim().is_empty() {
                skill.effects.prompt.trim()
            } else {
                body.trim()
            };
            if prompt.is_empty() {
                continue;
            }
            section.push_str(&format!(
                "\n\n## {}\n{}",
                skill.slug,
                limit_chars(prompt, 2000)
            ));
        }
        sections.push(section);
    }

    if !small && !invocable.is_empty() {
        let short = crate::harness_options::short_system();
        let mut section = String::from(if short {
            "Local skills; call `invoke_skill` with the slug when one is relevant instead of guessing its instructions:"
        } else {
            "Enabled local skills are available in this session. Use `invoke_skill` with the listed slug when a skill is relevant instead of guessing its full instructions.\n\nEnabled local skills:"
        });
        for skill in invocable.iter().take(40) {
            if short {
                section.push_str(&short_catalog_line(
                    &skill.slug,
                    &skill.description,
                    &skill.trigger,
                ));
                continue;
            }
            let trigger = if skill.trigger.trim().is_empty() {
                "model-invoked".to_string()
            } else {
                format!("trigger: {}", catalog_one_line(&skill.trigger))
            };
            section.push_str(&format!(
                "\n- {}: {} ({})",
                skill.slug,
                catalog_one_line(&skill.description),
                trigger
            ));
            if let Some(effects) = skill_effects_summary(&skill.effects) {
                section.push_str(&format!("; effects: {effects}"));
            }
        }
        if invocable.len() > 40 {
            section.push_str(&format!(
                "\n- ... {} more skill(s) omitted from the catalog; find one with `invoke_skill` and `query`.",
                invocable.len() - 40
            ));
        }
        sections.push(section);
    }

    let mut auto_loaded = Vec::new();
    for skill in invocable
        .iter()
        .filter(|skill| {
            skill_fires_at_session_start(skill, workspace_root, role)
                || active_skills
                    .map(|active| active.iter().any(|slug| slug == &skill.slug))
                    .unwrap_or(false)
        })
        .take(8)
    {
        let Some(raw) = rightkit_agent_skills::manifest::read_bounded_skill_source(&skill.path)
        else {
            continue;
        };
        let body = skill_prompt_body(&raw);
        if body.trim().is_empty() {
            continue;
        }
        auto_loaded.push(format!(
            "## {}\n{}",
            skill.slug,
            limit_chars(body.trim(), 2000)
        ));
    }
    if !auto_loaded.is_empty() {
        let mut section = String::from("Auto-loaded skill instructions:");
        section.push('\n');
        section.push_str(&auto_loaded.join("\n\n"));
        sections.push(section);
    }

    if sections.is_empty() {
        return None;
    }
    Some(sections.join("\n\n"))
}

#[cfg(test)]
mod short_catalog_tests {
    use super::{short_catalog_line, SHORT_DESCRIPTION_CHARS};

    #[test]
    fn a_short_line_names_the_skill_its_purpose_and_its_own_trigger() {
        let line = short_catalog_line("brand", &"voice ".repeat(100), "");
        assert!(line.starts_with("\n- brand: voice voice"));
        assert!(line.chars().count() <= SHORT_DESCRIPTION_CHARS + "\n- brand: ".len());
        let line = short_catalog_line("repro", "Reproduce first.", "bug fix");
        assert_eq!(line, "\n- repro: Reproduce first. (trigger: bug fix)");
    }
}
