//! Seeding the store from a copy the app ships, with real files in a folder of the test's own: a
//! copy is published only when every pinned file verifies, and nothing is left behind.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use rightkit_models::suite::catalog::{ModelSpec, ModelTier, SpecFile, SpecSource};
use rightkit_models::suite::{EntryState, ModelStore, SeedOutcome, VerifyMode};

const WEIGHTS: &[u8] = b"good-weights";
const VOICE: &[u8] = b"voice";

const SPEC: ModelSpec = ModelSpec {
    id: "seeded-model",
    label: "Seeded model",
    tier: ModelTier::Base,
    entitlement: false,
    version: "seed-v1",
    size_hint_bytes: 0,
    files: &[
        SpecFile {
            path: "weights.bin",
            sha256: Some("58a00ab17c979d6e0a0809dd232bd8187a81df6021820491b32ee74f4e6fedc3"),
            size: Some(12),
        },
        SpecFile {
            path: "sub/voice.txt",
            sha256: Some("c57d7e92019708b614c90fa3685cd644f543a60153fb99ec9b67c381a245fb2a"),
            size: Some(5),
        },
    ],
    source: SpecSource::Files(&[]),
    legacy_dirs: &[],
    retired_legacy_paths: &[],
    retired_store_ids: &[],
};

/// A folder of its own for one test, removed at the end.
struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rightkit-models-seed-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("models")).unwrap();
        Self(dir)
    }

    fn models(&self) -> PathBuf {
        self.0.join("models")
    }

    fn entry(&self) -> PathBuf {
        self.models().join(SPEC.id)
    }

    fn store(&self) -> ModelStore {
        ModelStore::at_models_root(self.models(), "scraperight")
    }

    /// The copy the app ships.
    fn bundle(&self, weights: &[u8]) -> PathBuf {
        let dir = self.0.join("bundle");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("weights.bin"), weights).unwrap();
        fs::write(dir.join("sub/voice.txt"), VOICE).unwrap();
        dir
    }

    fn leftovers(&self) -> Vec<String> {
        fs::read_dir(self.models())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".staging-") || name.contains(".replaced-"))
            .collect()
    }

    fn assert_published(&self) {
        let status = self.store().status(&SPEC, VerifyMode::Full);
        assert_eq!(status.state, EntryState::Ready);
        assert_eq!(fs::read(self.entry().join("weights.bin")).unwrap(), WEIGHTS);
        assert_eq!(fs::read(self.entry().join("sub/voice.txt")).unwrap(), VOICE);
        assert_eq!(self.leftovers(), Vec::<String>::new());
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_entry(entry: &Path, weights: &[u8]) {
    fs::create_dir_all(entry).unwrap();
    fs::write(entry.join("weights.bin"), weights).unwrap();
}

#[test]
fn verified_bundle_is_published_with_subdirs_and_orphans_swept() {
    let root = Root::new();
    let bundle = root.bundle(WEIGHTS);
    fs::create_dir_all(root.models().join("seeded-model.staging-1")).unwrap();
    fs::create_dir_all(root.models().join("seeded-model.replaced-2")).unwrap();
    assert_eq!(
        root.store().seed_from_dir(&SPEC, &bundle),
        Ok(SeedOutcome::Seeded)
    );
    root.assert_published();
}

#[test]
fn corrupt_bundle_is_never_published_and_leaves_no_staging() {
    let root = Root::new();
    // The right size, other bytes: only the hash can tell.
    let bundle = root.bundle(b"evil-weights");
    let error = root.store().seed_from_dir(&SPEC, &bundle).unwrap_err();
    assert!(error.contains("weights.bin"), "{error}");
    assert!(!root.entry().exists());
    assert_eq!(root.leftovers(), Vec::<String>::new());
}

#[test]
fn a_bundle_without_one_of_its_files_is_not_published_and_the_old_copy_stays() {
    let root = Root::new();
    let bundle = root.bundle(WEIGHTS);
    fs::remove_file(bundle.join("sub/voice.txt")).unwrap();
    write_entry(&root.entry(), b"old");
    assert!(root.store().seed_from_dir(&SPEC, &bundle).is_err());
    assert_eq!(fs::read(root.entry().join("weights.bin")).unwrap(), b"old");
    assert_eq!(root.leftovers(), Vec::<String>::new());
}

#[test]
fn a_new_seed_keeps_the_apps_own_files() {
    let root = Root::new();
    let bundle = root.bundle(WEIGHTS);
    write_entry(&root.entry(), b"old");
    fs::write(root.entry().join("notes.txt"), b"mine").unwrap();
    assert_eq!(
        root.store().seed_from_dir(&SPEC, &bundle),
        Ok(SeedOutcome::Seeded)
    );
    root.assert_published();
    assert_eq!(fs::read(root.entry().join("notes.txt")).unwrap(), b"mine");
    assert!(!root.entry().join("weights.bin.previous").exists());
}

/// Killed between its two renames, a seed leaves the old entry only under the replaced name.
#[test]
fn a_seed_killed_half_way_loses_neither_the_old_copy_nor_the_apps_files() {
    let root = Root::new();
    let replaced = root.models().join("seeded-model.replaced-1");
    write_entry(&replaced, b"old");
    fs::write(replaced.join("notes.txt"), b"mine").unwrap();

    // The next seed cannot finish: the old copy is back in its place.
    let bad = root.bundle(b"evil-weights");
    assert!(root.store().seed_from_dir(&SPEC, &bad).is_err());
    assert_eq!(fs::read(root.entry().join("weights.bin")).unwrap(), b"old");

    let good = root.bundle(WEIGHTS);
    assert_eq!(
        root.store().seed_from_dir(&SPEC, &good),
        Ok(SeedOutcome::Seeded)
    );
    root.assert_published();
    assert_eq!(fs::read(root.entry().join("notes.txt")).unwrap(), b"mine");
}

#[test]
fn already_verified_destination_is_left_alone() {
    let root = Root::new();
    let bundle = root.bundle(WEIGHTS);
    root.store().seed_from_dir(&SPEC, &bundle).unwrap();
    // A second start with a damaged bundle must not touch the good copy.
    root.bundle(b"evil-weights");
    assert_eq!(
        root.store().seed_from_dir(&SPEC, &bundle),
        Ok(SeedOutcome::AlreadyComplete)
    );
    root.assert_published();
}

#[test]
fn stale_partial_destination_is_replaced_by_verified_copy() {
    let root = Root::new();
    let bundle = root.bundle(WEIGHTS);
    write_entry(&root.entry(), b"trunc");
    assert_eq!(
        root.store().seed_from_dir(&SPEC, &bundle),
        Ok(SeedOutcome::Seeded)
    );
    root.assert_published();
}

#[test]
fn missing_bundle_reports_no_source() {
    let root = Root::new();
    assert_eq!(
        root.store().seed_from_dir(&SPEC, &root.0.join("absent")),
        Ok(SeedOutcome::NoSource)
    );
    assert!(!root.entry().exists());
}

#[test]
fn a_manifest_inside_the_bundle_is_not_trusted() {
    let root = Root::new();
    let bundle = root.bundle(WEIGHTS);
    fs::write(bundle.join("manifest.json"), b"{\"id\":\"other\"}").unwrap();
    assert_eq!(
        root.store().seed_from_dir(&SPEC, &bundle),
        Ok(SeedOutcome::Seeded)
    );
    let manifest = fs::read_to_string(root.entry().join("manifest.json")).unwrap();
    assert!(manifest.contains("seed-v1"), "{manifest}");
    root.assert_published();
}
