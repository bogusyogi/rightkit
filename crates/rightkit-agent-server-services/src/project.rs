//! Consistent persistent project-rule keys and skill activation for each workspace.
use rightkit_agent_server_contract::api_stores::{
    strip_verbatim_prefix, PersistentPermissionRule, PersistentPermissionRuleStore,
};
use std::path::{Path as FsPath, PathBuf};
/// Key for a workspace's project permission rules, so one folder spelled differently
/// (`C:\Repo` / `c:/repo/`, `/Users/a/proj/` / `/Users/a/proj`, a symlinked path) finds the same
/// rules. An existing folder is canonicalised (links resolved; the Windows `\\?\` prefix
/// dropped), then the trust-key rules apply: forward slashes, no trailing separator. Case is
/// folded on Windows and macOS, whose default file systems ignore case.
pub fn project_rule_key(workspace_root: &str) -> String {
    let trimmed = workspace_root.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // An unknown folder on another computer keeps its text as the key; resolving it would contact
    // that computer.
    let resolved = (!rightkit_agent_server_contract::api_stores::is_unknown_network_root(trimmed))
        .then(|| std::fs::canonicalize(trimmed).ok())
        .flatten()
        .map(|path| strip_verbatim_prefix(&path.to_string_lossy()))
        .unwrap_or_else(|| strip_verbatim_prefix(trimmed));
    project_rule_key_with(&resolved, cfg!(any(windows, target_os = "macos")))
}

fn project_rule_key_with(workspace_root: &str, fold_case: bool) -> String {
    let mut key = workspace_root.trim().replace('\\', "/");
    let drive_root =
        |k: &str| k.len() == 3 && k.as_bytes()[0].is_ascii_alphabetic() && k.ends_with(":/");
    while key.len() > 1 && key.ends_with('/') && !drive_root(&key) {
        key.pop();
    }
    if fold_case {
        key = key.to_lowercase();
    }
    key
}

/// Every stored rule for `workspace_root`, as `(stored key, index in that key's list)`, in a
/// stable order (stored keys sorted). Stored keys are compared by [`project_rule_key`], so
/// entries written under older spellings still apply. The list route, session seeding and
/// deletion all use this one view, so an index means the same rule everywhere.
pub fn project_rule_slots(
    store: &PersistentPermissionRuleStore,
    workspace_root: &str,
) -> Vec<(String, usize)> {
    let key = project_rule_key(workspace_root);
    if key.is_empty() {
        return Vec::new();
    }
    let mut stored: Vec<&String> = store
        .projects
        .keys()
        .filter(|stored| project_rule_key(stored) == key)
        .collect();
    stored.sort();
    stored
        .into_iter()
        .flat_map(|stored| {
            (0..store.projects[stored].len()).map(move |index| (stored.clone(), index))
        })
        .collect()
}

/// The project rules that apply to `workspace_root` (see [`project_rule_slots`]).
pub fn project_rules_for(
    store: &PersistentPermissionRuleStore,
    workspace_root: &str,
) -> Vec<PersistentPermissionRule> {
    project_rule_slots(store, workspace_root)
        .into_iter()
        .map(|(stored, index)| store.projects[&stored][index].clone())
        .collect()
}

/// The activation store: `<state root>/workspace-skills.json`.
pub fn workspace_skill_store_path() -> Option<PathBuf> {
    rightkit_agent_config::state_root().map(|root| root.join("workspace-skills.json"))
}

/// Stage the activated project skills of `workspace_root` for a session and return the staging
/// folder to scan like an installed one, or `None` (untrusted workspace, no store, or nothing
/// activated). Staged copies hold exactly the activated content.
pub fn stage_activated_project_skills(workspace_root: &FsPath, trusted: bool) -> Option<PathBuf> {
    if !trusted {
        return None;
    }
    let store_path = workspace_skill_store_path()?;
    let key = rightkit_agent_config::workspace_trust_key(&workspace_root.to_string_lossy());
    let store = rightkit_agent_skills::ActivationStore::load(&store_path);
    let stage = store_path
        .parent()?
        .join("workspace-skills-active")
        .join(rightkit_agent_skills::skill_digest(key.as_bytes()));
    match rightkit_agent_skills::materialize_activated_project_skills(
        workspace_root,
        trusted,
        &key,
        &store,
        &stage,
    ) {
        Ok(staged) => staged,
        Err(error) => {
            // Nothing is staged: a stale copy of a de-activated skill must not reach a session.
            tracing::warn!(
                stage = %stage.display(),
                error = %error,
                "could not stage the activated project skills"
            );
            None
        }
    }
}

#[cfg(test)]
mod project_rule_key_tests {
    use super::*;

    fn rule(pattern: &str, effect: &str) -> PersistentPermissionRule {
        PersistentPermissionRule {
            pattern: pattern.to_string(),
            effect: effect.to_string(),
        }
    }

    #[test]
    fn spellings_of_one_folder_share_a_key() {
        assert_eq!(
            project_rule_key_with("/Users/a/proj/", false),
            "/Users/a/proj"
        );
        assert_eq!(project_rule_key_with(" C:\\Repo\\ ", true), "c:/repo");
        assert_eq!(project_rule_key_with("c:/repo", true), "c:/repo");
        assert_eq!(project_rule_key_with("C:\\", true), "c:/");
        assert_eq!(project_rule_key_with("/", false), "/");
        // Case is kept where the platform rule says so.
        assert_ne!(
            project_rule_key_with("/a/Proj", false),
            project_rule_key_with("/a/proj", false)
        );
        assert_eq!(strip_verbatim_prefix(r"\\?\C:\Repo"), r"C:\Repo");
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\host\share"),
            r"\\host\share"
        );
        assert_eq!(project_rule_key(""), "");
    }

    #[test]
    fn existing_folder_matches_through_trailing_separator_and_link() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("proj");
        std::fs::create_dir_all(&real).unwrap();
        let plain = real.to_string_lossy().to_string();
        let trailing = format!("{plain}{}", std::path::MAIN_SEPARATOR);
        assert_eq!(project_rule_key(&plain), project_rule_key(&trailing));
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert_eq!(
                project_rule_key(&link.to_string_lossy()),
                project_rule_key(&plain)
            );
        }
    }

    #[test]
    fn rules_stored_under_another_spelling_still_apply() {
        let mut store = PersistentPermissionRuleStore::default();
        store.projects.insert(
            "/nonexistent/ws/".to_string(),
            vec![rule("Bash(rm:*)", "deny")],
        );
        store.projects.insert(
            "/nonexistent/ws".to_string(),
            vec![rule("Read(*)", "allow")],
        );
        store.projects.insert(
            "/nonexistent/other".to_string(),
            vec![rule("Edit(*)", "deny")],
        );
        let rules = project_rules_for(&store, "/nonexistent/ws");
        assert_eq!(rules.len(), 2);
        assert!(rules.iter().any(|r| r.pattern == "Bash(rm:*)"));
        assert!(!rules.iter().any(|r| r.pattern == "Edit(*)"));
        // Stable order: the slots view is sorted by stored key.
        let slots = project_rule_slots(&store, "/nonexistent/ws/");
        assert_eq!(slots[0], ("/nonexistent/ws".to_string(), 0));
        assert_eq!(slots[1], ("/nonexistent/ws/".to_string(), 0));
    }
}
