use super::*;
use rightkit_password_vault::KdfParams;

// rk-test: contract
#[test]
fn native_restore_is_invisible_until_publish_and_never_replaces_an_existing_file() {
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let fixture = Fixture(
        std::env::temp_dir().join(crate::random_id("rp-restore-stage-").expect("fixture id")),
    );
    std::fs::create_dir(&fixture.0).expect("synthetic root");
    rightkit_fs::ensure_private_dir(&fixture.0).expect("private synthetic root");
    let target = fixture.0.join("vault.rkpv");
    let source = Vault::create_in_memory("synthetic only words", "Personal", KdfParams::minimum())
        .expect("source");
    let sealed = source.to_bytes().expect("portable backup");

    assert!(PreparedNativeVault::new(&target, b"invalid sealed input").is_err());
    assert!(!target.exists());

    let prepared = PreparedNativeVault::new(&target, &sealed).expect("native stage");
    assert!(!target.exists());
    std::fs::write(&target, b"concurrent synthetic winner").expect("other writer wins");
    assert!(prepared.publish().is_err());
    assert_eq!(
        std::fs::read(&target).expect("preserved"),
        b"concurrent synthetic winner"
    );

    let clean = fixture.0.join("other.vault");
    let prepared = PreparedNativeVault::new(&clean, &sealed).expect("next stage");
    prepared.publish().expect("publish");
    assert!(std::fs::read(&clean)
        .expect("native")
        .starts_with(b"SQLite format 3\0"));
    assert_eq!(
        Vault::open(&clean)
            .expect("reopen")
            .to_bytes()
            .expect("export"),
        sealed
    );
}
