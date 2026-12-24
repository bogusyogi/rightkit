//! rightkit-agent-skills — skill manifests and the trigger DSL.
//!
//! Skills carry TOML frontmatter with a `trigger` expression written in a
//! small boolean DSL. This crate provides a hand-written lexer, recursive
//! descent parser, and evaluator for that DSL, plus manifest loading.

pub mod commands;
pub mod custom_commands;
pub mod draft;
pub mod host_catalog;
pub mod inline_shell;
#[cfg(feature = "skill-library")]
pub mod library;
pub mod manifest;
pub mod registry_catalog;
pub mod registry_install;
pub mod routing;
pub mod shared_roots;
pub mod trigger;

pub use commands::{CommandAction, CommandInfo, CommandRegistry, CommandResult, SlashCommand};
pub use draft::{
    Actor, DraftError, EnableReport, Enablement, Receipt, ReceiptOutcome, SkillDraft, SkillLibrary,
    SkillStep, SkillVersion, MAX_DRAFT_STEPS,
};
pub use manifest::{
    normalize_skill_pack_github_url, HostSkillMetadata, SkillCategory, SkillEffects, SkillError,
    SkillGateMode, SkillLifecycle, SkillManifest, SkillPackageMetadata,
};
pub use routing::PathAffinityRouter;
pub use shared_roots::{
    discover_project_skill_candidates, materialize_activated_project_skills,
    project_shared_skill_dir, project_skill_roots, skill_digest, user_claude_skill_dir,
    user_shared_skill_dir, ActivationStore, ProjectSkillCandidate, PROJECT_SKILL_DIRS,
    SHARED_SKILL_DIR,
};
pub use trigger::{
    evaluate_trigger, evaluate_with_regex, CmpOp, CompiledTrigger, Expr, TriggerBinder,
    TriggerContext, TriggerError,
};
