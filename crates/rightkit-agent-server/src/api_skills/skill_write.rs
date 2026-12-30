use super::*;

/// Create the skill file `<dir>/<slug>.md`. Any skill already there under that slug, a folder with a
/// `SKILL.md` included, is the user's and answers 409; the same text again is no change.
pub(super) fn create_skill_file(
    dir: &FsPath,
    slug: &str,
    content: &str,
) -> Result<PathBuf, StatusCode> {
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
pub(super) fn refuse_oversized_skill(content: &str) -> Result<(), StatusCode> {
    if content.len() > rightkit_agent_skills::registry_install::MAX_SKILL_SOURCE_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(())
}

/// `<dir>/<slug>/SKILL.md` would be hidden by a `<dir>/<slug>.md` beside it.
pub(super) fn refuse_skill_folder(dir: &FsPath, slug: &str) -> Result<(), StatusCode> {
    match dir.join(slug).join("SKILL.md").symlink_metadata() {
        Ok(_) => Err(StatusCode::CONFLICT),
        Err(_) => Ok(()),
    }
}

/// Create, change and delete skills and their governance store one request at a time, across the
/// host's processes. Not reentrant: a handler takes it once, before it reads what it will change.
pub(super) fn lock_skill_changes(
    dirs: &[PathBuf],
) -> Result<rightkit_fs::lock::FileLock, StatusCode> {
    let path = skill_governance_store_path(dirs)?;
    crate::store_write::lock_store(&path, "skills").map_err(|error| {
        tracing::error!(%error, "skill request refused");
        StatusCode::INTERNAL_SERVER_ERROR
    })
}

/// A new skill in `dir` would hide one of the user's own that another skill folder has under the
/// same name. A skill the host bundles may be replaced by the user's.
pub(super) fn refuse_hiding_a_skill(
    dirs: &[PathBuf],
    dir: &FsPath,
    slug: &str,
) -> Result<(), StatusCode> {
    if dir.join(format!("{slug}.md")).exists() {
        return Ok(());
    }
    let others: Vec<PathBuf> = dirs
        .iter()
        .filter(|other| other.as_path() != dir && !is_bundled_skills_dir(other))
        .cloned()
        .collect();
    match find_skill_item(&others, slug) {
        Some(_) => Err(StatusCode::CONFLICT),
        None => Ok(()),
    }
}

/// The text a quarantine of `slug` would replace: `None` when there is none, 409 when the store did
/// not write it (or it cannot be read), so a skill the user made or edited is never replaced.
pub(super) fn replaceable_skill_text(
    dir: &FsPath,
    slug: &str,
    store: &SkillGovernanceStore,
) -> Result<Option<String>, StatusCode> {
    refuse_skill_folder(dir, slug)?;
    let path = dir.join(format!("{slug}.md"));
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
        Ok(_) => {}
    }
    let text = rightkit_agent_skills::manifest::read_bounded_skill_source(&path)
        .ok_or(StatusCode::CONFLICT)?;
    // Activating or retiring a skill changes these two fields of the text the store wrote.
    let as_written = set_skill_lifecycle_in_content(
        &set_skill_enabled_in_content(&text, false),
        SkillLifecycle::Quarantined,
    );
    let hash = skill_content_hash(&as_written);
    store
        .versions
        .iter()
        .any(|version| version.slug == slug && version.content_hash == hash)
        .then_some(Some(text))
        .ok_or(StatusCode::CONFLICT)
}

/// A skill as the API answers it. `fingerprint` is the SHA-256 of `content`, as for a workspace file.
pub(super) fn skill_with_content_json(item: &SkillItem, content: &str) -> serde_json::Value {
    serde_json::json!({
        "skill": skill_item_json(item),
        "content": content,
        "fingerprint": rightkit_fs::digest::sha256_bytes(content.as_bytes()),
    })
}

pub(super) fn skill_content_hash(content: &str) -> String {
    format!(
        "sha256:{}",
        rightkit_fs::digest::sha256_bytes(content.as_bytes())
    )
}

/// Materialize proposal `index` as a quarantined skill in `dir`. The replaced text goes into the
/// version record, and the record is on disk before the file changes. The caller holds
/// [`lock_skill_changes`].
pub(super) fn quarantine_proposal(
    dir: &FsPath,
    store_path: &FsPath,
    store: &mut SkillGovernanceStore,
    index: usize,
    reason: Option<&str>,
) -> Result<SkillVersionRecord, StatusCode> {
    let before = store.clone();
    let proposal = store.proposals[index].clone();
    let previous = replaceable_skill_text(dir, &proposal.slug, store)?;
    let content = proposal_content_for_quarantine(&proposal);
    refuse_oversized_skill(&content)?;
    let now = unix_timestamp_secs();
    let next_version = next_skill_version(store, &proposal.slug);
    let version = SkillVersionRecord {
        id: format!("{}-v{}", proposal.slug, next_version),
        slug: proposal.slug.clone(),
        version: next_version,
        content_hash: skill_content_hash(&content),
        parent_hash: previous.as_deref().map(skill_content_hash),
        previous_content: previous.clone(),
        proposal_id: Some(proposal.id.clone()),
        change_reason: reason
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .unwrap_or("proposal quarantined")
            .chars()
            .take(500)
            .collect(),
        created_at_unix_secs: now,
    };
    store.proposals[index].status = SkillProposalStatus::Quarantined;
    store.proposals[index].updated_at_unix_secs = now;
    store.versions.push(version.clone());
    store.audit_log.push(governance_audit_entry(
        "proposal",
        &proposal.id,
        Some(&proposal.slug),
        "quarantine",
        reason,
        false,
    ));
    write_skill_governance_store(store_path, store)?;
    if let Err(status) = replace_skill_text(dir, &proposal.slug, previous.as_deref(), &content) {
        // A write can fail after it replaced or cut off the old text, which only the record then has.
        let now = rightkit_agent_skills::manifest::read_bounded_skill_source(
            &dir.join(format!("{}.md", proposal.slug)),
        );
        if status == StatusCode::CONFLICT || now == previous {
            write_skill_governance_store(store_path, &before)?;
            *store = before;
        }
        return Err(status);
    }
    Ok(version)
}

/// Write `content` where the skill's text is still `previous`, else 409. An editor does not take
/// [`lock_skill_changes`], so the text is read again right before it is replaced.
pub(super) fn replace_skill_text(
    dir: &FsPath,
    slug: &str,
    previous: Option<&str>,
    content: &str,
) -> Result<(), StatusCode> {
    if previous.is_none() {
        return create_skill_file(dir, slug, content).map(|_| ());
    }
    let path = dir.join(format!("{slug}.md"));
    let now = rightkit_agent_skills::manifest::read_bounded_skill_source(&path);
    if now.as_deref() != previous {
        return Err(StatusCode::CONFLICT);
    }
    crate::store_write::write_store_file(&path, content.as_bytes())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
mod skill_write_tests {
    use super::*;

    const USER_TEXT: &str = "+++\nname = \"notes\"\n+++\n\nmy own steps";

    fn store_with(slug: &str, contents: &[&str]) -> SkillGovernanceStore {
        let proposals = contents
            .iter()
            .enumerate()
            .map(|(index, content)| SkillProposalRecord {
                id: format!("p{index}"),
                slug: slug.to_string(),
                title: slug.to_string(),
                summary: "summary".to_string(),
                proposed_content: content.to_string(),
                content_hash: skill_content_hash(content),
                status: SkillProposalStatus::Proposed,
                source_session_id: None,
                source_task_id: None,
                created_at_unix_secs: 1,
                updated_at_unix_secs: 1,
            })
            .collect();
        SkillGovernanceStore {
            proposals,
            ..SkillGovernanceStore::default()
        }
    }

    #[test]
    fn an_install_never_replaces_another_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = create_skill_file(dir.path(), "notes", USER_TEXT).unwrap();
        assert_eq!(
            create_skill_file(dir.path(), "notes", "other"),
            Err(StatusCode::CONFLICT)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), USER_TEXT);
        assert_eq!(create_skill_file(dir.path(), "notes", USER_TEXT), Ok(path));
    }

    #[test]
    fn a_text_too_long_to_be_read_again_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("governance.json");
        let limit = rightkit_agent_skills::registry_install::MAX_SKILL_SOURCE_BYTES;
        let long = "x".repeat(limit + 1);
        let refused = Err(StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(create_skill_file(dir.path(), "notes", &long), refused);
        let mut store = store_with("notes", &[&long]);
        let quarantined = quarantine_proposal(dir.path(), &store_path, &mut store, 0, None);
        assert_eq!(quarantined.err(), refused.err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_install_does_not_hide_a_skill_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("notes")).unwrap();
        std::fs::write(dir.path().join("notes/SKILL.md"), USER_TEXT).unwrap();
        assert_eq!(
            create_skill_file(dir.path(), "notes", "other"),
            Err(StatusCode::CONFLICT)
        );
        assert!(!dir.path().join("notes.md").exists());
    }

    #[test]
    fn a_quarantine_refuses_a_text_the_store_did_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("governance.json");
        let skill = dir.path().join("notes.md");
        std::fs::write(&skill, USER_TEXT).unwrap();
        let mut store = store_with("notes", &["first"]);
        let refused = quarantine_proposal(dir.path(), &store_path, &mut store, 0, None);
        assert_eq!(refused.err(), Some(StatusCode::CONFLICT));
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), USER_TEXT);
        assert!(!store_path.exists());

        // One the store wrote is the user's too once edited.
        std::fs::remove_file(&skill).unwrap();
        quarantine_proposal(dir.path(), &store_path, &mut store, 0, None).unwrap();
        let edited = std::fs::read_to_string(&skill).unwrap() + "\nand one more";
        std::fs::write(&skill, &edited).unwrap();
        let refused = quarantine_proposal(dir.path(), &store_path, &mut store, 0, None);
        assert_eq!(refused.err(), Some(StatusCode::CONFLICT));
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), edited);
    }

    #[test]
    fn a_text_edited_after_the_check_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("notes.md");
        std::fs::write(&skill, USER_TEXT).unwrap();
        for checked in [None, Some("the text at the check")] {
            assert_eq!(
                replace_skill_text(dir.path(), "notes", checked, "new"),
                Err(StatusCode::CONFLICT)
            );
            assert_eq!(std::fs::read_to_string(&skill).unwrap(), USER_TEXT);
        }
        assert_eq!(
            replace_skill_text(dir.path(), "notes", Some(USER_TEXT), "new"),
            Ok(())
        );
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), "new");
    }

    #[test]
    fn a_damaged_store_is_kept_aside_and_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("governance.json");
        std::fs::write(&store_path, "{\"versions\": [").unwrap();
        assert!(load_skill_governance_store(&store_path).versions.is_empty());
        write_skill_governance_store(&store_path, &store_with("notes", &["first"])).unwrap();
        let kept = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".damaged-"))
            .count();
        assert_eq!(kept, 1);
    }

    async fn post(state: &DaemonState, path: &str, body: serde_json::Value) -> StatusCode {
        use tower::ServiceExt;
        let request = axum::http::Request::post(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let answer = skills_routes()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap();
        answer.status()
    }

    #[tokio::test]
    async fn the_routes_answer_409_and_leave_the_users_skills_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (own, shared) = (dir.path().join("own"), dir.path().join("shared"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(shared.join("plans")).unwrap();
        std::fs::write(own.join("notes.md"), USER_TEXT).unwrap();
        std::fs::write(shared.join("plans/SKILL.md"), USER_TEXT).unwrap();
        let mut state = crate::scratch_state::scratch_daemon();
        state.skill_dirs = vec![own.clone(), shared.clone()];

        for slug in ["notes", "plans"] {
            let install = serde_json::json!({"slug": slug, "content": "other"});
            assert_eq!(
                post(&state, "/skills/install", install).await,
                StatusCode::CONFLICT,
                "{slug}"
            );
            let proposal =
                serde_json::json!({"id": slug, "slug": slug, "summary": "s", "content": "other"});
            assert_eq!(
                post(&state, "/skills/proposals", proposal).await,
                StatusCode::OK
            );
            let quarantine = format!("/skills/proposals/{slug}/quarantine");
            assert_eq!(
                post(&state, &quarantine, serde_json::json!({})).await,
                StatusCode::CONFLICT,
                "{slug}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(own.join("notes.md")).unwrap(),
            USER_TEXT
        );
        assert!(!own.join("plans.md").exists());
        let store = load_skill_governance_store(&skill_governance_store_path(&[own]).unwrap());
        assert!(store.versions.is_empty());

        let install = serde_json::json!({"slug": "new", "content": "steps"});
        assert_eq!(
            post(&state, "/skills/install", install).await,
            StatusCode::OK
        );
    }

    #[test]
    fn a_quarantine_keeps_the_text_it_replaces_with_its_version() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("governance.json");
        let skill = dir.path().join("notes.md");
        let mut store = store_with("notes", &["first", "---\nname: notes\n---\n\nsecond"]);
        let first = quarantine_proposal(dir.path(), &store_path, &mut store, 0, None).unwrap();
        assert_eq!((first.version, first.previous_content), (1, None));

        let written = std::fs::read_to_string(&skill).unwrap();
        let active = set_skill_lifecycle_in_content(
            &set_skill_enabled_in_content(&written, true),
            SkillLifecycle::Active,
        );
        std::fs::write(&skill, &active).unwrap();

        let second = quarantine_proposal(dir.path(), &store_path, &mut store, 1, None).unwrap();
        assert_eq!(second.version, 2);
        assert_eq!(second.parent_hash, Some(skill_content_hash(&active)));
        assert!(std::fs::read_to_string(&skill).unwrap().contains("second"));
        let kept = load_skill_governance_store(&store_path);
        assert_eq!(kept.versions[1].previous_content, Some(active));
    }
}
