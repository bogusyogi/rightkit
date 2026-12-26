use rightkit_agent_skills::manifest::{SkillLifecycle, SkillManifest};

/// The one skill file the repository ships reads as it did before limits were made strict.
#[test]
fn the_shipped_pulse_skill_reads_the_same() {
    let skill = SkillManifest::from_markdown(include_str!(
        "../../../ax/internal/plugin/testdata/golden/skills/pulse/SKILL.md"
    ))
    .expect("parse");
    assert_eq!(skill.name, "pulse");
    assert_eq!(
        skill.description,
        "Message AI chats on paired machines through Pulse chat; use when the user mentions \
         another machine, the Dell/Mac, a chat elsewhere, or asks to tell/ask a session on \
         another computer."
    );
    assert!(skill.enabled);
    assert_eq!(skill.lifecycle, SkillLifecycle::Active);
    assert!(skill.effects.allowed_tools.is_empty());
    assert!(skill.effects.disallowed_tools.is_empty());
    assert!(skill.path_affinity.is_empty());
    assert!(skill.body.starts_with("# pulse"));
    assert!(skill.validate().is_ok());
}
