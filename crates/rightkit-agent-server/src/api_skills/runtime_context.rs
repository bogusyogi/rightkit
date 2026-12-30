use super::*;

/// Collapse whitespace to a single line and cap at 240 chars so one skill cannot bloat the catalog.
pub(super) fn catalog_one_line(s: &str) -> String {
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

pub(crate) fn skill_runtime_context_with_behavioral(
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
