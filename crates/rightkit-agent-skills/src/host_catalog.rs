//! The host-traits [`SkillCatalog`] over this crate's manifests, discovery and triggers.
//!
//! A host calls [`install_skill_catalog`] once at start-up; the agent crates then ask it for skills
//! through `rightkit-agent-host-traits`. Host names (the `metadata:` key of a `SKILL.md`) are the
//! ones `rightkit-agent-config` holds when a file is parsed.

use rightkit_agent_host_traits::{
    SkillCatalog, SkillCatalogRoot, SkillEffects, SkillManifestSummary, TriggerContext,
    TriggeredSkill,
};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

struct ManifestSkillCatalog;

/// Install this crate's skill catalog as the process-wide host catalog, replacing any other.
pub fn install_skill_catalog() {
    rightkit_agent_host_traits::install_skill_catalog(Arc::new(ManifestSkillCatalog));
}

fn declares_frontmatter(markdown: &str) -> bool {
    let head = crate::manifest::frontmatter_head(markdown);
    head.starts_with("---") || head.starts_with("+++")
}

impl SkillCatalog for ManifestSkillCatalog {
    fn parse_manifest(&self, markdown: &str) -> Option<SkillManifestSummary> {
        if !declares_frontmatter(markdown) {
            return Some(SkillManifestSummary {
                name: String::new(),
                description: String::new(),
                body: markdown.to_string(),
                tags: Vec::new(),
                active: true,
                lifecycle: format!("{:?}", crate::SkillLifecycle::Active),
            });
        }
        let manifest = crate::SkillManifest::from_markdown(markdown).ok()?;
        Some(SkillManifestSummary {
            active: manifest.is_active(),
            lifecycle: format!("{:?}", manifest.lifecycle),
            name: manifest.name,
            description: manifest.description,
            body: manifest.body,
            tags: manifest.tags,
        })
    }

    fn triggered_skills(
        &self,
        skill_dirs: &[PathBuf],
        context: &TriggerContext,
    ) -> Vec<TriggeredSkill> {
        let mut trigger = crate::TriggerContext::new();
        for (key, value) in context.values() {
            trigger.set(key.as_str(), value.as_str());
        }
        trigger.trigger_type = context.trigger_type.clone();
        trigger.trigger_payload = context.trigger_payload.clone();
        discover_triggered_skills(skill_dirs)
            .into_iter()
            .filter(|skill| skill_triggers(skill, &trigger))
            .collect()
    }

    fn list_catalog(
        &self,
        roots: &[SkillCatalogRoot],
        query: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let discovery_roots: Vec<(crate::manifest::SkillSourceScope, PathBuf)> = roots
            .iter()
            .map(|root| (scope_of(&root.scope), root.path.clone()))
            .collect();
        let skills = crate::manifest::discover_skill_roots(&discovery_roots);
        let catalog = crate::registry_catalog::build_catalog(&skills);
        let rows = crate::registry_catalog::search_catalog(&catalog, query.unwrap_or_default());
        serde_json::to_value(rows).map_err(|error| error.to_string())
    }
}

fn scope_of(label: &str) -> crate::manifest::SkillSourceScope {
    use crate::manifest::SkillSourceScope;
    match label {
        "bundled" => SkillSourceScope::Bundled,
        "workspace_compatibility" | "compatibility" => SkillSourceScope::WorkspaceCompatibility,
        "workspace" | "project" => SkillSourceScope::Workspace,
        _ => SkillSourceScope::User,
    }
}

fn skill_triggers(skill: &TriggeredSkill, context: &crate::TriggerContext) -> bool {
    let trigger_matched = !skill.trigger.trim().is_empty()
        && crate::evaluate_trigger(&skill.trigger, context).unwrap_or(false);
    let affinity_matched = context.get("file_path").is_some_and(|file_path| {
        // The tool's own spelling, and the same path inside the workspace.
        let relative = workspace_relative(file_path, context.get("workspace_root"));
        skill_matches_path_affinity(skill, file_path)
            || skill_matches_path_affinity(skill, &relative)
    });
    trigger_matched || affinity_matched
}

/// `file_path` as a path inside the workspace, with `.` and `..` resolved by name. A path outside the
/// workspace keeps its own start.
fn workspace_relative(file_path: &str, workspace_root: Option<&str>) -> String {
    let plain = |path: &str| {
        let mut resolved = PathBuf::new();
        for component in Path::new(path.strip_prefix(r"\\?\").unwrap_or(path)).components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir if resolved.file_name().is_some() => {
                    resolved.pop();
                }
                other => resolved.push(other),
            }
        }
        resolved
    };
    let path = plain(file_path);
    let inside = workspace_root
        .map(plain)
        .and_then(|root| path.strip_prefix(root).ok().map(Path::to_path_buf));
    inside.unwrap_or(path).to_string_lossy().into_owned()
}

fn skill_matches_path_affinity(skill: &TriggeredSkill, file_path: &str) -> bool {
    if skill.path_affinity.is_empty() {
        return false;
    }
    let mut router = crate::PathAffinityRouter::new();
    for pattern in &skill.path_affinity {
        if router.add_rule(pattern, &skill.slug).is_err() {
            return false;
        }
    }
    router
        .route(file_path)
        .iter()
        .any(|slug| slug == &skill.slug)
}

/// The first folder that has a skill decides about it: a skill the user edited or retired there does
/// not fire from a later folder.
fn discover_triggered_skills(skill_dirs: &[PathBuf]) -> Vec<TriggeredSkill> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in skill_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let (slug, skill_path) = if path.is_dir() {
                let Some(slug) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if dir.join(format!("{slug}.md")).is_file() {
                    continue;
                }
                (slug.to_string(), path.join("SKILL.md"))
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                let Some(slug) = path.file_stem().and_then(|name| name.to_str()) else {
                    continue;
                };
                (slug.to_string(), path)
            } else {
                continue;
            };
            if !is_valid_skill_slug(&slug) || seen.contains(&slug) {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&skill_path) else {
                continue;
            };
            seen.insert(slug.clone());
            let manifest = match crate::SkillManifest::from_markdown(&raw) {
                Ok(manifest) => manifest,
                Err(error) => {
                    crate::manifest::warn_rejected(&skill_path, &raw, &error);
                    continue;
                }
            };
            if manifest.category == crate::SkillCategory::Behavioral {
                continue;
            }
            if !manifest.is_active()
                || manifest.disable_model_invocation
                || (manifest.trigger.trim().is_empty() && manifest.path_affinity.is_empty())
            {
                continue;
            }
            if let Err(error) = manifest.validate() {
                crate::manifest::warn_rejected(&skill_path, &raw, &error);
                continue;
            }
            out.push(TriggeredSkill {
                slug,
                description: manifest.description,
                trigger: manifest.trigger,
                path_affinity: manifest.path_affinity,
                effects: SkillEffects {
                    execution_mode: manifest.effects.execution_mode,
                    allowed_tools: manifest.effects.allowed_tools,
                    disallowed_tools: manifest.effects.disallowed_tools,
                    prompt: manifest.effects.prompt,
                },
            });
        }
    }
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    out
}

fn is_valid_skill_slug(slug: &str) -> bool {
    !slug.trim().is_empty()
        && !slug.contains("..")
        && !slug.contains('/')
        && !slug.contains('\\')
        && slug
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_pattern_matches_however_the_tool_spells_the_path() {
        let workspace = tempfile::tempdir().unwrap();
        let skills = workspace.path().join("skills");
        std::fs::create_dir_all(&skills).unwrap();
        std::fs::write(
            skills.join("guard.md"),
            "---\nname: guard\ndescription: d\npath_affinity: [\"secrets/**\"]\ndisallowed_tools: [write_file]\n---\nBody.",
        )
        .unwrap();
        let matches = |file_path: String| {
            let mut context = TriggerContext::new();
            context.set("workspace_root", workspace.path().display().to_string());
            context.set("file_path", file_path);
            !ManifestSkillCatalog
                .triggered_skills(std::slice::from_ref(&skills), &context)
                .is_empty()
        };
        assert!(matches("secrets/k".into()));
        assert!(matches("./secrets/k".into()));
        assert!(matches("src/../secrets/k".into()));
        assert!(matches(
            workspace
                .path()
                .join("secrets")
                .join("k")
                .display()
                .to_string()
        ));
        assert!(!matches("public/k".into()));
    }

    #[test]
    fn a_byte_order_mark_does_not_make_a_disabled_skill_active() {
        for text in [
            "\u{feff}---\nname: s\ndescription: d\nenabled: false\n---\nSteps.",
            "\u{feff}+++\nname = \"s\"\ndescription = \"d\"\nenabled = false\n+++\nSteps.",
        ] {
            let summary = ManifestSkillCatalog.parse_manifest(text).unwrap();
            assert!(!summary.active, "{text}");
            assert_eq!(summary.name, "s");
        }
    }

    #[test]
    fn a_skill_retired_in_the_first_folder_does_not_fire_from_a_later_one() {
        let scratch = tempfile::tempdir().unwrap();
        let (own, bundled) = (scratch.path().join("own"), scratch.path().join("bundled"));
        let text = |lifecycle: &str| {
            format!("+++\nname = \"review\"\ndescription = \"d\"\nenabled = true\npath_affinity = [\"*.rs\"]\nlifecycle = \"{lifecycle}\"\n+++\n\nSteps.")
        };
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(bundled.join("review")).unwrap();
        std::fs::write(bundled.join("review/SKILL.md"), text("active")).unwrap();
        let dirs = [own.clone(), bundled];
        assert_eq!(discover_triggered_skills(&dirs).len(), 1);
        std::fs::write(own.join("review.md"), text("retired")).unwrap();
        assert!(discover_triggered_skills(&dirs).is_empty());
    }
}
