//! Skill manifest loading from TOML frontmatter in markdown files.

mod github_url;
mod parser;
#[cfg(feature = "skill-library")]
pub mod strict;
pub(crate) use parser::frontmatter_head;

pub use github_url::normalize_skill_pack_github_url;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

use crate::trigger::{TriggerBinder, TriggerError};
use parser::{
    default_skill_priority, extract_frontmatter, fold_yaml_multiline, is_readable_limit,
    parse_gate_mode, parse_inline_list, parse_known_lifecycle, parse_skill_category,
    parse_skill_lifecycle, parse_tool_list, split_tool_names, split_yaml, strip_comment, unquote,
    Flow,
};

/// The key under `metadata:` that held this product's fields before the host named itself, still
/// read by the default host.
const LEGACY_DEFAULT_METADATA_KEY: &str = "rightkit-agent";

/// Internal section marker while the YAML reader is inside the host's own `metadata:` block.
const HOST_METADATA_SECTION: &str = "metadata.host";

/// Whether `key`, found under `metadata:` in a skill file, names the host's own section: the
/// host's slug (`coderight` for a host named `CODERIGHT`), resolved on every call so a host that
/// names itself at start-up is honoured. The default host (slug `rightkit`) also reads
/// `rightkit-agent`.
fn is_host_metadata_key(key: &str) -> bool {
    let slug = rightkit_agent_config::host_slug();
    key == slug
        || (slug.eq_ignore_ascii_case(rightkit_agent_config::DEFAULT_ENV_PREFIX)
            && key == LEGACY_DEFAULT_METADATA_KEY)
}

/// Move the host's own `[metadata.<slug>]` table of a native TOML manifest to `metadata.host`,
/// the field [`SkillPackageMetadata`] deserialises. An explicit `metadata.host` wins.
fn adopt_host_metadata_key(root: &mut toml::Table) {
    let Some(toml::Value::Table(metadata)) = root.get_mut("metadata") else {
        return;
    };
    if metadata.contains_key("host") {
        return;
    }
    let Some(key) = metadata
        .keys()
        .find(|key| is_host_metadata_key(key))
        .cloned()
    else {
        return;
    };
    if let Some(section) = metadata.remove(&key) {
        metadata.insert("host".to_string(), section);
    }
}

/// Errors that can occur while loading or validating a skill manifest.
#[derive(Debug, Error)]
pub enum SkillError {
    /// The frontmatter block was missing or malformed.
    #[error("frontmatter error: {0}")]
    Frontmatter(String),
    /// The frontmatter TOML failed to parse.
    #[error("toml error: {0}")]
    Toml(String),
    /// The trigger expression was malformed.
    #[error("trigger error: {0}")]
    Trigger(#[from] TriggerError),
    /// Installation or provenance error for external skill packs.
    #[error("install error: {0}")]
    Install(String),
}

/// Runtime effects a skill declares: tool allow/deny lists and execution guidance.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct SkillEffects {
    /// Guidance execution mode the skill wants the agent to adopt when it
    /// fires, e.g. "review", "test-first", "plan-first", or "careful".
    #[serde(default, alias = "execution_mode")]
    pub execution_mode: String,
    /// Runtime-enforced allow-list for matching PreToolUse events.
    #[serde(default, alias = "allowed_tools")]
    pub allowed_tools: Vec<String>,
    /// Runtime-enforced deny-list for matching PreToolUse events.
    #[serde(default, alias = "disallowed_tools", alias = "denied_tools")]
    pub disallowed_tools: Vec<String>,
    /// Short guidance prompt fragment to include in triggered-skill hints.
    #[serde(default)]
    pub prompt: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum SkillCategory {
    #[default]
    Tool,
    Behavioral,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum SkillLifecycle {
    Proposed,
    Quarantined,
    Benchmarked,
    Approved,
    #[default]
    Active,
    Retired,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SkillGateMode {
    Hard,
    Soft,
    Mixed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkillPackageMetadata {
    #[serde(default)]
    pub host: HostSkillMetadata,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostSkillMetadata {
    #[serde(default)]
    pub category: Option<SkillCategory>,
    #[serde(default, alias = "requires_toolsets")]
    pub requires_toolsets: Vec<String>,
    #[serde(default, alias = "fallback_for_toolsets")]
    pub fallback_for_toolsets: Vec<String>,
    #[serde(default)]
    pub config: serde_json::Value,
    #[serde(default, alias = "gate_mode")]
    pub gate_mode: Option<SkillGateMode>,
    #[serde(default, alias = "benchmark_ids")]
    pub benchmark_ids: Vec<String>,
}

/// A skill manifest. Parsed from either Anthropic-style YAML frontmatter
/// (`---` delimited — the `SKILL.md` standard) or the host's native TOML
/// frontmatter (`+++` delimited, which adds the trigger DSL).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillManifest {
    /// The skill's unique name.
    pub name: String,
    /// A human-readable description. For Anthropic skills this is how the model
    /// decides *when* to use the skill, so it must be present and specific.
    pub description: String,
    /// The trigger DSL expression that controls when the skill fires. Empty for
    /// Anthropic `SKILL.md` skills (the model invokes them by description).
    #[serde(default)]
    pub trigger: String,
    /// Whether the skill is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Governance lifecycle. Only active skills are loaded into model context
    /// or returned by `invoke_skill`; other states remain visible to inventory
    /// and review surfaces.
    #[serde(default, alias = "status")]
    pub lifecycle: SkillLifecycle,
    /// Optional package/version provenance fields accepted from external
    /// `SKILL.md` formats.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub compatibility: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(
        default,
        alias = "requiredEnvironmentVariables",
        alias = "required_env",
        alias = "requiredEnv"
    )]
    pub required_environment_variables: Vec<String>,
    #[serde(default)]
    pub metadata: SkillPackageMetadata,
    /// Skill category. Tool skills are discoverable/invocable; behavioral
    /// skills compose into the session instruction layer.
    #[serde(default)]
    pub category: SkillCategory,
    /// Lower numbers compose earlier when multiple behavioral skills are active.
    #[serde(default = "default_skill_priority")]
    pub priority: i32,
    /// Prevent automatic model invocation hints/catalog entries for
    /// side-effectful skills. Direct user-requested `invoke_skill` calls can
    /// still load the skill by slug.
    #[serde(
        default,
        alias = "disableModelInvocation",
        alias = "disable-model-invocation"
    )]
    pub disable_model_invocation: bool,
    /// Free-form tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Glob patterns for file-path affinity. Runtime file-path events can use
    /// these patterns to suggest the skill without duplicating that condition
    /// in the trigger DSL.
    #[serde(default)]
    pub path_affinity: Vec<String>,
    /// Runtime effects. Tool allow/deny lists are enforced for matching
    /// PreToolUse events; execution mode and prompt remain model guidance.
    #[serde(default)]
    pub effects: SkillEffects,
    /// The markdown body — the skill's actual instructions. Populated for
    /// `SKILL.md` skills (where the body *is* the skill); empty for trigger-only
    /// native manifests.
    #[serde(default)]
    pub body: String,
}

/// The limit a `SKILL.md` key sets, under the one name its spellings share: any letter case, with
/// `_`, `-` or neither between the words.
fn limit_field(key: &str) -> Option<&'static str> {
    match key.to_ascii_lowercase().replace('-', "_").as_str() {
        "allowed_tools" | "allowedtools" => Some("allowed_tools"),
        "disallowed_tools" | "disallowedtools" | "denied_tools" | "deniedtools" => {
            Some("disallowed_tools")
        }
        "path_affinity" | "pathaffinity" | "file_patterns" | "filepatterns" => {
            Some("path_affinity")
        }
        _ => None,
    }
}

/// A limit a `+++` manifest writes under a name, or in a table, that serde passes over.
fn unread_toml_limit(manifest: &toml::Table) -> Option<&str> {
    let top = manifest.keys().filter(|key| *key != "path_affinity");
    let effects = manifest.get("effects").and_then(toml::Value::as_table);
    let effects = effects.into_iter().flat_map(|table| table.keys());
    let effects = effects.filter(|key| {
        !matches!(
            key.as_str(),
            "allowedTools"
                | "allowed_tools"
                | "disallowedTools"
                | "disallowed_tools"
                | "denied_tools"
        )
    });
    top.chain(effects)
        .find(|key| limit_field(key).is_some())
        .map(String::as_str)
}

/// Whether a line starts by naming a tool or path limit, however it is wrapped or spelled.
fn names_limit(line: &str) -> bool {
    let line = line.trim_start();
    if line.starts_with('#') {
        return false;
    }
    let word = line
        .split_whitespace()
        .filter(|word| !word.starts_with(['!', '&']))
        .map(|word| word.trim_start_matches(|ch: char| !ch.is_alphanumeric()))
        .find(|word| !word.is_empty())
        .and_then(|word| {
            word.split(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '-')
                .next()
        })
        .unwrap_or_default();
    limit_field(word).is_some()
}

/// Whether any word of a line is the name of a tool or path limit.
fn mentions_limit(line: &str) -> bool {
    line.split(|ch: char| ch.is_whitespace() || "{}[],:\"'".contains(ch))
        .any(names_limit)
}

/// The names of a tool limit, or the error that keeps the skill from loading.
fn tool_names(key: &str, value: &str) -> Result<Vec<String>, SkillError> {
    parse_tool_list(value).ok_or_else(|| unreadable_names(key))
}

fn unreadable_names(key: &str) -> SkillError {
    SkillError::Frontmatter(format!(
        "'{key}' is not a list of names, so the skill is not loaded"
    ))
}

/// Whether a frontmatter line could set a limit in a way the line reader would pass over: a merge,
/// an explicit, flow, anchored, aliased, tagged or escaped key, or a limit not written as `key:`.
/// `top` says the line is at the outermost indent.
fn hides_limit(line: &str, top: bool) -> bool {
    let key = line.split_once(':').map_or(line, |(key, _)| key.trim());
    key == "<<"
        || (top && line.starts_with(['?', '{', '&', '*', '!']))
        || (line.starts_with('"') && key.contains('\\'))
        || (names_limit(line) && !(line.contains(':') && limit_field(key).is_some()))
}

impl SkillManifest {
    /// Parse a skill from a markdown file, auto-detecting the frontmatter style:
    /// `---` → Anthropic `SKILL.md` (YAML), `+++` → the host's native (TOML).
    pub fn from_markdown(text: &str) -> Result<SkillManifest, SkillError> {
        let trimmed = frontmatter_head(text);
        if trimmed.starts_with("---") {
            Self::from_yaml_frontmatter(text)
        } else if trimmed.starts_with("+++") {
            Self::from_frontmatter(text)
        } else {
            Err(SkillError::Frontmatter(
                "missing frontmatter ('---' for SKILL.md, '+++' for native)".to_string(),
            ))
        }
    }

    /// Parse an Anthropic-style `SKILL.md`: YAML frontmatter between `---` lines
    /// (`name` + `description` required), with the markdown body kept as the
    /// skill's instructions. No `trigger` — the model invokes by description.
    pub fn from_yaml_frontmatter(text: &str) -> Result<SkillManifest, SkillError> {
        let (front, body) = split_yaml(text)?;
        let mut name = None;
        let mut description = None;
        let mut trigger = String::new();
        let mut enabled = true; // an authored SKILL.md is active by default
        let mut lifecycle = SkillLifecycle::Active;
        let mut lifecycle_declared = false;
        let mut version = None;
        let mut author = None;
        let mut compatibility = Vec::new();
        let mut platforms = Vec::new();
        let mut required_environment_variables = Vec::new();
        let mut metadata = SkillPackageMetadata::default();
        let mut category = SkillCategory::Tool;
        let mut priority = default_skill_priority();
        let mut disable_model_invocation = false;
        let mut tags = Vec::new();
        let mut path_affinity = Vec::new();
        let mut effects = SkillEffects::default();
        let mut section = String::new();
        let lines = fold_yaml_multiline(front);
        let meaningful =
            |line: &&String| !line.trim().is_empty() && !line.trim_start().starts_with('#');
        let indent_of = |line: &str| line.chars().take_while(|ch| ch.is_whitespace()).count();
        let top = lines
            .iter()
            .find(meaningful)
            .map_or(0, |line| indent_of(line));
        let mut limits_set = Vec::new();
        let mut flow = Flow::default();
        // YAML also breaks a line at a lone carriage return, which would hide what follows it.
        if front.lines().any(|line| line.contains('\r')) {
            return Err(SkillError::Frontmatter(
                "a lone carriage return inside the frontmatter".to_string(),
            ));
        }
        for (at, line) in lines.iter().enumerate() {
            if !meaningful(&line) {
                continue;
            }
            let indent = indent_of(line);
            let line = line.trim();
            // A limit anywhere inside a `{…}` mapping is not read, however many lines it spans.
            let in_map = flow.read(line);
            if hides_limit(line, indent <= top) || (in_map && mentions_limit(line)) {
                return Err(SkillError::Frontmatter(format!(
                    "'{line}' is YAML that is not read and could lose a limit, so the skill is \
                     not loaded"
                )));
            }
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let key = k.trim();
            let limit = limit_field(key);
            // A limit loses its comment before its quotes.
            let written = if limit.is_some() {
                strip_comment(v)
            } else {
                v.trim()
            };
            let v = unquote(written);
            // A tool or path limit that cannot be read must not become an empty or partial one.
            if let Some(field) = limit {
                if limits_set.contains(&field) {
                    return Err(SkillError::Frontmatter(format!(
                        "'{key}' sets a limit that is already set, so the skill is not loaded"
                    )));
                }
                limits_set.push(field);
                // Only another `key:` line may follow; anything else continues this value.
                let unread = lines[at + 1..].iter().find(meaningful).is_some_and(|next| {
                    indent_of(next) > indent
                        || !next.contains(':')
                        || next.trim_start().starts_with(['-', '[', '{'])
                });
                if unread || !is_readable_limit(written) {
                    return Err(SkillError::Frontmatter(format!(
                        "'{key}' is not a list of names, so the skill is not loaded"
                    )));
                }
                if strip_comment(&v).is_empty() {
                    continue;
                }
            }
            if v.is_empty() {
                if section == "metadata" && is_host_metadata_key(key) {
                    section = HOST_METADATA_SECTION.to_string();
                } else if indent == 0 {
                    section = key.to_string();
                }
                continue;
            }
            if section == HOST_METADATA_SECTION
                && matches!(
                    key,
                    "category"
                        | "requires_toolsets"
                        | "requiresToolsets"
                        | "fallback_for_toolsets"
                        | "fallbackForToolsets"
                        | "gate_mode"
                        | "gateMode"
                        | "benchmark_ids"
                        | "benchmarkIds"
                )
            {
                match key {
                    "category" => metadata.host.category = Some(parse_skill_category(&v)),
                    "requires_toolsets" | "requiresToolsets" => {
                        metadata.host.requires_toolsets = parse_inline_list(&v)
                    }
                    "fallback_for_toolsets" | "fallbackForToolsets" => {
                        metadata.host.fallback_for_toolsets = parse_inline_list(&v)
                    }
                    "gate_mode" | "gateMode" => metadata.host.gate_mode = parse_gate_mode(&v),
                    "benchmark_ids" | "benchmarkIds" => {
                        metadata.host.benchmark_ids = parse_inline_list(&v)
                    }
                    _ => {}
                }
                continue;
            }
            match limit {
                Some("allowed_tools") => effects.allowed_tools = tool_names(key, &v)?,
                Some("disallowed_tools") => effects.disallowed_tools = tool_names(key, &v)?,
                Some(_) => path_affinity = parse_inline_list(&v),
                None => {}
            }
            match key {
                "name" => name = Some(v),
                "description" => description = Some(v),
                "trigger" => trigger = v,
                "enabled" => {
                    enabled = matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "true" | "yes" | "on" | "1"
                    )
                }
                "lifecycle" => {
                    lifecycle = parse_skill_lifecycle(&v);
                    lifecycle_declared = true;
                }
                // `status` is an older spelling of `lifecycle`. It never overrides a `lifecycle`
                // line (governance rewrites that line to quarantine a skill), and a value that is
                // not a lifecycle name changes nothing.
                "status" => {
                    let known = parse_known_lifecycle(&v).filter(|_| !lifecycle_declared);
                    if let Some(known) = known {
                        lifecycle = known;
                    }
                }
                "version" => version = Some(v),
                "author" => author = Some(v),
                "compatibility" => compatibility = parse_inline_list(&v),
                "platforms" => platforms = parse_inline_list(&v),
                "required_environment_variables"
                | "requiredEnvironmentVariables"
                | "required_env"
                | "requiredEnv" => required_environment_variables = parse_inline_list(&v),
                "category" => category = parse_skill_category(&v),
                "priority" | "merge_priority" | "mergePriority" => {
                    priority = v
                        .parse::<i32>()
                        .unwrap_or_else(|_| default_skill_priority())
                }
                "disable_model_invocation"
                | "disableModelInvocation"
                | "disable-model-invocation" => disable_model_invocation = v == "true",
                "tags" => tags = parse_inline_list(&v),
                "execution_mode" | "executionMode" => effects.execution_mode = v,
                "effect_prompt" | "effectPrompt" => effects.prompt = v,
                _ => {}
            }
        }
        let name = name.filter(|s| !s.is_empty()).ok_or_else(|| {
            SkillError::Frontmatter("SKILL.md frontmatter missing 'name'".to_string())
        })?;
        let description = description.filter(|s| !s.is_empty()).ok_or_else(|| {
            SkillError::Frontmatter("SKILL.md frontmatter missing 'description'".to_string())
        })?;
        Ok(SkillManifest {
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
            body: body.trim().to_string(),
        })
    }

    /// Parse a manifest from a markdown file whose top is a TOML frontmatter
    /// block delimited by `+++` lines. The remaining body is ignored for now.
    pub fn from_frontmatter(text: &str) -> Result<SkillManifest, SkillError> {
        let frontmatter = extract_frontmatter(text)?;
        let mut table: toml::Table =
            toml::from_str(frontmatter).map_err(|e| SkillError::Toml(e.to_string()))?;
        if let Some(key) = unread_toml_limit(&table) {
            return Err(SkillError::Frontmatter(format!(
                "'{key}' sets a limit that is not read, so the skill is not loaded"
            )));
        }
        adopt_host_metadata_key(&mut table);
        let mut manifest: SkillManifest = table
            .try_into()
            .map_err(|e| SkillError::Toml(e.to_string()))?;
        let effects = &mut manifest.effects;
        for (key, list) in [
            ("allowedTools", &mut effects.allowed_tools),
            ("disallowedTools", &mut effects.disallowed_tools),
        ] {
            *list = split_tool_names(list).ok_or_else(|| unreadable_names(key))?;
        }
        Ok(manifest)
    }

    /// Validate the manifest. Every path-affinity pattern must compile as a
    /// glob, and a trigger expression, if present, must compile; an empty
    /// trigger (Anthropic `SKILL.md`) is valid (model-invoked).
    pub fn validate(&self) -> Result<(), SkillError> {
        let mut router = crate::routing::PathAffinityRouter::new();
        for pattern in &self.path_affinity {
            router
                .add_rule(pattern, &self.name)
                .map_err(|e| SkillError::Frontmatter(format!("path_affinity: {e}")))?;
        }
        if self.trigger.trim().is_empty() {
            return Ok(());
        }
        let binder = TriggerBinder::new();
        binder.compile(&self.trigger)?;
        Ok(())
    }

    pub fn is_active(&self) -> bool {
        self.enabled && self.lifecycle == SkillLifecycle::Active
    }
}

/// Precedence class attached to every automatically discovered skill source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSourceScope {
    Bundled,
    User,
    WorkspaceCompatibility,
    Workspace,
}

/// One normalized skill declaration used by the unified capability index.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredSkill {
    pub manifest: SkillManifest,
    pub path: PathBuf,
    pub scope: SkillSourceScope,
}

/// Discover skill manifests from ordered roots, deduplicating by manifest
/// name. Higher-precedence scopes replace lower-precedence declarations.
/// Symlinks and paths escaping their canonical root are ignored.
pub fn discover_skill_roots(roots: &[(SkillSourceScope, PathBuf)]) -> Vec<DiscoveredSkill> {
    let mut by_name = BTreeMap::<String, DiscoveredSkill>::new();
    let mut ordered = roots.to_vec();
    ordered.sort_by_key(|(scope, _)| *scope);

    for (scope, root) in ordered {
        let Ok(canonical_root) = root.canonicalize() else {
            continue;
        };
        let mut candidates = Vec::new();
        collect_skill_candidates(&canonical_root, &canonical_root, 0, &mut candidates);
        candidates.sort();
        for path in candidates {
            let Some(raw) = read_bounded_skill_source(&path) else {
                continue;
            };
            let manifest = match SkillManifest::from_markdown(&raw) {
                Ok(manifest) => manifest,
                Err(error) => {
                    warn_rejected(&path, &raw, &error);
                    continue;
                }
            };
            if let Err(error) = manifest.validate() {
                warn_rejected(&path, &raw, &error);
                continue;
            }
            by_name.insert(
                manifest.name.clone(),
                DiscoveredSkill {
                    manifest,
                    path,
                    scope,
                },
            );
        }
    }

    by_name.into_values().collect()
}

/// A rejected skill's tool limits are lost with it, so say which one it is. A file with no
/// frontmatter declares none.
pub(crate) fn warn_rejected(path: &Path, raw: &str, error: &SkillError) {
    let head = frontmatter_head(raw);
    if head.starts_with("---") || head.starts_with("+++") {
        eprintln!("[skills] rejected {}: {error}", path.display());
    }
}

/// Read a skill source only when it is a regular file (symlinks are followed; discovery
/// roots legitimately symlink) no larger than the install-path size limit. FIFOs, devices
/// and oversized files are treated as unreadable and never loaded whole.
pub fn read_bounded_skill_source(path: &Path) -> Option<String> {
    use std::io::Read;
    let limit = crate::registry_install::MAX_SKILL_SOURCE_BYTES;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut raw = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut raw).ok()?;
    (raw.len() <= limit).then_some(raw)
}

fn collect_skill_candidates(
    canonical_root: &Path,
    directory: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > 3 || out.len() >= 256 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    // Name order, so the candidate cap keeps the same files on every run.
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if out.len() >= 256 {
            break;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let Ok(canonical) = path.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(canonical_root) {
            continue;
        }
        if file_type.is_dir() {
            collect_skill_candidates(canonical_root, &canonical, depth + 1, out);
        } else if file_type.is_file()
            && (path.file_name().is_some_and(|name| name == "SKILL.md")
                || path.extension().is_some_and(|extension| extension == "md"))
        {
            out.push(canonical);
        }
    }
}

#[cfg(test)]
#[path = "manifest_tests.rs"]
mod manifest_tests;
