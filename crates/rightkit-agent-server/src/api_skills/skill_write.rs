/// Create the skill file `<dir>/<slug>.md`. Any skill already there under that slug, a folder with a
/// `SKILL.md` included, is the user's and answers 409; the same text again is no change.
fn create_skill_file(dir: &FsPath, slug: &str, content: &str) -> Result<PathBuf, StatusCode> {
    use rightkit_fs::{AtomicOptions, AtomicWriteOptions, FsError, ReplaceMode};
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

/// `<dir>/<slug>/SKILL.md` would be hidden by a `<dir>/<slug>.md` beside it.
fn refuse_skill_folder(dir: &FsPath, slug: &str) -> Result<(), StatusCode> {
    match dir.join(slug).join("SKILL.md").symlink_metadata() {
        Ok(_) => Err(StatusCode::CONFLICT),
        Err(_) => Ok(()),
    }
}

/// The text a quarantine of `slug` would replace: `None` when there is none, 409 when the store did
/// not write it (or it cannot be read), so a skill the user made or edited is never replaced.
fn replaceable_skill_text(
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

fn skill_content_hash(content: &str) -> String {
    format!(
        "sha256:{}",
        rightkit_fs::digest::sha256_bytes(content.as_bytes())
    )
}

/// Materialize proposal `index` as a quarantined skill in `dir`. The replaced text goes into the
/// version record, and the record is on disk before the file changes.
fn quarantine_proposal(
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
    let written = if previous.is_none() {
        create_skill_file(dir, &proposal.slug, &content).map(|_| ())
    } else {
        let path = dir.join(format!("{}.md", proposal.slug));
        crate::store_write::write_store_file(&path, content.as_bytes())
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    };
    if let Err(status) = written {
        write_skill_governance_store(store_path, &before)?;
        return Err(status);
    }
    Ok(version)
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
