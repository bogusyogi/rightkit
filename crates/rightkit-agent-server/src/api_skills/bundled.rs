/// In the folder the product writes: the hash of the text it last wrote for each bundled skill, as
/// `{slug: hash}`. The file also marks the folder as the product's.
const BUNDLED_RECORD: &str = ".written.json";
/// A bundled skill the user deleted is kept under this name, which no skill reader opens.
const HIDDEN_BUNDLED_SKILL: &str = "SKILL.md.hidden";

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
        let root = rightkit_agent_config::state_root()?.join("bundled-skills");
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

/// Bring `root` to this build's texts. A text there that the last build did not write is the user's:
/// it is first kept in the user's own folder, the first of `own`. A skill the user deleted stays
/// hidden. The caller holds [`lock_skill_changes`].
fn write_bundled_skills(
    root: &FsPath,
    own: &[PathBuf],
    bundled: &[crate::host_options::BundledSkill],
) -> std::io::Result<()> {
    let record = root.join(BUNDLED_RECORD);
    let mut written: std::collections::BTreeMap<String, String> = std::fs::read(&record)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let untouched = !record.exists() && matches_the_digest_of_earlier_builds(root, bundled);
    for (slug, text) in bundled {
        let dir = root.join(slug);
        let hidden = dir.join(HIDDEN_BUNDLED_SKILL);
        let deleted = hidden.is_file();
        let path = if deleted {
            hidden
        } else {
            dir.join("SKILL.md")
        };
        let on_disk = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if on_disk.as_deref() != Some(text.as_bytes()) {
            if let Some(old) = on_disk.filter(|_| !deleted && !untouched) {
                if written.get(*slug) != Some(&rightkit_fs::digest::sha256_bytes(&old)) {
                    keep_edited_skill(own, slug, &old)?;
                }
            }
            std::fs::create_dir_all(&dir)?;
            crate::store_write::write_store_file(&path, text.as_bytes())?;
        }
        written.insert(
            slug.to_string(),
            rightkit_fs::digest::sha256_bytes(text.as_bytes()),
        );
    }
    crate::store_write::write_store_file(&record, &serde_json::to_vec_pretty(&written)?)?;
    match std::fs::remove_file(root.join(".digest")) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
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

/// Keep a bundled skill's edited text as the user's own skill. Where the user has another skill of
/// that name, which already hid this one, it is kept beside it under a name no skill reader opens.
fn keep_edited_skill(own: &[PathBuf], slug: &str, text: &[u8]) -> std::io::Result<()> {
    let dir = own
        .first()
        .ok_or_else(|| std::io::Error::other("the user has no skills folder"))?;
    std::fs::create_dir_all(dir)?;
    if find_skill_item(own, slug).is_none() {
        let kept = std::str::from_utf8(text).map(|text| create_skill_file(dir, slug, text));
        if matches!(kept, Ok(Ok(_))) {
            return Ok(());
        }
    }
    let hash = rightkit_fs::digest::sha256_bytes(text);
    let kept = dir.join(format!("{slug}.kept-{}.txt", &hash[..12]));
    crate::store_write::write_store_file(&kept, text)
}

fn is_bundled_skills_dir(dir: &FsPath) -> bool {
    dir.join(BUNDLED_RECORD).is_file()
}

/// Hide the bundled skill `slug`, if there is one, from every reader, this build's and the next's.
fn hide_bundled_skill(dirs: &[PathBuf], slug: &str) -> std::io::Result<()> {
    for dir in dirs.iter().filter(|dir| is_bundled_skills_dir(dir)) {
        let skill = dir.join(slug).join("SKILL.md");
        if skill.is_file() {
            std::fs::rename(&skill, dir.join(slug).join(HIDDEN_BUNDLED_SKILL))?;
        }
    }
    Ok(())
}

/// Write the changed text of `item`, whose text is `previous`, and return the skill as it is then.
/// A bundled skill is the product's: its changed text becomes the user's own skill, which is found
/// first. The caller holds [`lock_skill_changes`].
fn write_changed_skill(
    dirs: &[PathBuf],
    item: &SkillItem,
    previous: &str,
    content: &str,
) -> Result<(SkillItem, String), StatusCode> {
    refuse_oversized_skill(content)?;
    let (mut path, mut dir, mut kind) = (item.path.clone(), item.directory.clone(), &*item.kind);
    if content != previous {
        if is_bundled_skills_dir(&item.directory) {
            dir = managed_skill_dir(dirs)?;
            kind = "file";
            path = create_skill_file(&dir, &item.slug, content)?;
        } else {
            crate::store_write::write_store_file(&path, content.as_bytes())
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
    }
    load_skill_item(&item.slug, &path, &dir, kind).ok_or(StatusCode::NOT_FOUND)
}

#[cfg(test)]
mod bundled_tests {
    use super::*;

    const OLD: &str = "+++\nname = \"review\"\n+++\n\nthe product's old steps";
    const NEW: &str = "+++\nname = \"review\"\n+++\n\nthe product's new steps";
    const EDITED: &str = "+++\nname = \"review\"\n+++\n\nmy own steps";

    struct Folders {
        _scratch: tempfile::TempDir,
        own: PathBuf,
        shared: PathBuf,
        bundled: PathBuf,
    }

    impl Folders {
        fn new() -> Self {
            let scratch = tempfile::tempdir().unwrap();
            let folder = |name: &str| scratch.path().join(name);
            Self {
                own: folder("skills"),
                shared: folder("shared"),
                bundled: folder("bundled-skills"),
                _scratch: scratch,
            }
        }

        fn start_build(&self, text: &'static str) {
            let own = [self.own.clone(), self.shared.clone()];
            write_bundled_skills(&self.bundled, &own, &[("review", text)]).unwrap();
        }

        fn dirs(&self) -> Vec<PathBuf> {
            vec![self.own.clone(), self.shared.clone(), self.bundled.clone()]
        }

        fn text(&self) -> Option<String> {
            find_skill_item(&self.dirs(), "review").map(|(_, text)| text)
        }

        fn product_file(&self) -> PathBuf {
            self.bundled.join("review/SKILL.md")
        }

        fn state(&self) -> DaemonState {
            let mut state = crate::scratch_state::scratch_daemon();
            state.skill_dirs = self.dirs();
            state
        }
    }

    async fn request(
        state: &DaemonState,
        method: &str,
        path: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        use tower::ServiceExt;
        let request = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let answer = skills_routes()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap();
        let status = answer.status();
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    #[test]
    fn a_new_build_replaces_only_the_products_own_text() {
        let folders = Folders::new();
        folders.start_build(OLD);
        folders.start_build(NEW);
        assert_eq!(folders.text().as_deref(), Some(NEW));
        assert!(!folders.own.exists());

        std::fs::write(folders.product_file(), EDITED).unwrap();
        folders.start_build(OLD);
        assert_eq!(folders.text().as_deref(), Some(EDITED));
        assert_eq!(
            std::fs::read_to_string(folders.product_file()).unwrap(),
            OLD
        );
        folders.start_build(NEW);
        assert_eq!(folders.text().as_deref(), Some(EDITED));
    }

    #[test]
    fn an_edit_from_before_the_record_is_kept_and_an_unedited_text_is_not_taken_for_one() {
        use std::hash::{Hash, Hasher};
        for (on_disk, expected) in [(OLD, NEW), (EDITED, EDITED)] {
            let folders = Folders::new();
            std::fs::create_dir_all(folders.bundled.join("review")).unwrap();
            std::fs::write(folders.product_file(), on_disk).unwrap();
            // What the builds before the record wrote.
            let shipped: &[crate::host_options::BundledSkill] = &[("review", OLD)];
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            shipped.hash(&mut hasher);
            let digest = format!("{:016x}", hasher.finish());
            std::fs::write(folders.bundled.join(".digest"), digest).unwrap();

            folders.start_build(NEW);
            assert_eq!(folders.text().as_deref(), Some(expected));
        }
    }

    #[test]
    fn an_edit_is_kept_beside_another_skill_of_that_name() {
        let folders = Folders::new();
        folders.start_build(OLD);
        std::fs::write(folders.product_file(), EDITED).unwrap();
        std::fs::create_dir_all(&folders.shared).unwrap();
        std::fs::write(folders.shared.join("review.md"), "from another agent").unwrap();
        folders.start_build(NEW);
        assert_eq!(folders.text().as_deref(), Some("from another agent"));
        let kept: Vec<_> = std::fs::read_dir(&folders.own)
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert_eq!(kept, [EDITED]);
    }

    #[tokio::test]
    async fn a_bundled_skill_is_changed_and_deleted_only_for_the_user() {
        let folders = Folders::new();
        folders.start_build(OLD);
        let state = folders.state();
        let (_, read) = request(&state, "GET", "/skills/review", json!({})).await;
        let save = json!({"content": EDITED, "expectedFingerprint": read["fingerprint"]});
        let (status, saved) = request(&state, "PUT", "/skills/review", save).await;
        assert_eq!(
            (status, &saved["content"]),
            (StatusCode::OK, &json!(EDITED))
        );
        assert_eq!(
            std::fs::read_to_string(folders.product_file()).unwrap(),
            OLD
        );
        folders.start_build(NEW);
        assert_eq!(folders.text().as_deref(), Some(EDITED));

        let (status, _) = request(&state, "DELETE", "/skills/review", json!({})).await;
        assert_eq!((status, folders.text()), (StatusCode::OK, None));
        folders.start_build(OLD);
        assert_eq!(folders.text(), None);
    }

    #[tokio::test]
    async fn a_retired_bundled_skill_stays_retired_in_the_next_build() {
        let folders = Folders::new();
        folders.start_build(OLD);
        let state = folders.state();
        let (status, _) = request(&state, "POST", "/skills/review/retire", json!({})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            std::fs::read_to_string(folders.product_file()).unwrap(),
            OLD
        );
        folders.start_build(NEW);
        let (item, _) = find_skill_item(&folders.dirs(), "review").unwrap();
        assert!(item.lifecycle == SkillLifecycle::Retired && !item.enabled);
    }

    #[tokio::test]
    async fn a_save_on_an_older_version_writes_nothing_and_answers_the_newer_text() {
        let folders = Folders::new();
        std::fs::create_dir_all(&folders.own).unwrap();
        let skill = folders.own.join("review.md");
        std::fs::write(&skill, OLD).unwrap();
        let state = folders.state();
        let (_, read) = request(&state, "GET", "/skills/review", json!({})).await;
        std::fs::write(&skill, NEW).unwrap();

        let save = |fingerprint: &serde_json::Value| json!({"content": EDITED, "expectedFingerprint": fingerprint});
        let (status, newer) =
            request(&state, "PUT", "/skills/review", save(&read["fingerprint"])).await;
        assert_eq!(
            (status, &newer["content"]),
            (StatusCode::CONFLICT, &json!(NEW))
        );
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), NEW);

        let (status, saved) =
            request(&state, "PUT", "/skills/review", save(&newer["fingerprint"])).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), EDITED);
        let (_, read) = request(&state, "GET", "/skills/review", json!({})).await;
        assert_eq!(read["fingerprint"], saved["fingerprint"]);
    }
}
