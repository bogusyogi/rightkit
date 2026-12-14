use rightkit_agent_skills::manifest::{SkillError, SkillManifest};

fn manifest(patterns: &str) -> SkillManifest {
    let text = format!(
        "---\nname: rust-style\ndescription: Rust style rules\npath_affinity: [{patterns}]\n---\nBody\n"
    );
    SkillManifest::from_markdown(&text).expect("parse")
}

#[test]
fn a_pattern_that_does_not_compile_fails_validation_and_names_the_pattern() {
    let skill = manifest("\"src/**/*.rs\", \"src/[a.rs\"");
    assert_eq!(skill.path_affinity.len(), 2);
    match skill.validate() {
        Err(SkillError::Frontmatter(message)) => {
            assert!(message.contains("src/[a.rs"), "{message}");
        }
        other => panic!("expected a frontmatter error, got {other:?}"),
    }
}

#[test]
fn patterns_that_compile_validate() {
    let skill = manifest("\"src/**/*.rs\", \"*.toml\"");
    assert!(skill.validate().is_ok());
}
