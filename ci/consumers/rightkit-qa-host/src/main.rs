use rightkit_qa_host::{enter, isolated, Launch, QaApp};
use std::path::{Path, PathBuf};

struct Sample;

fn folder() -> PathBuf {
    std::env::temp_dir().join(format!("rightkit-qa-host-consumer-{}", std::process::id()))
}

impl QaApp for Sample {
    const NAME: &'static str = "Sample";
    const LIVE_PROGRAM: &'static str = "rightkit-qa-host-sample-live";
    const DEV_PROGRAM: &'static str = "rightkit-qa-host-sample-dev";
    type Instance = ();

    fn use_production_data() {}
    fn data_roots() -> Vec<PathBuf> {
        vec![folder().join("Data")]
    }
    fn recovery_folder() -> PathBuf {
        folder().join("Data.qa-recovery")
    }
    fn data_key() -> Result<String, String> {
        Ok(String::new())
    }
    fn newest_work(_: &Path) -> Option<i64> {
        None
    }
    fn hold_single_instance() -> Result<(), String> {
        Ok(())
    }
}

fn main() {
    std::env::remove_var("RIGHTKIT_QA_CONTROL_TOKEN_FILE");
    assert!(matches!(enter::<Sample>(), Launch::Plain));
    assert!(rightkit_qa_host::owner_session().is_none());
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        assert!(rightkit_qa_host::admit_dev_entry().is_err());
        assert!(rightkit_qa_host::owner_session().is_none());
    }
    assert!(!folder().exists());
    assert_eq!(
        isolated::run_folder("sample", "SAMPLE_RUN", Some("run-one".into())).unwrap(),
        "sample/run-one"
    );
    for bad in ["../outside", "run-../outside", "run-", "run-one-"] {
        assert!(isolated::run_folder("sample", "SAMPLE_RUN", Some(bad.into())).is_err());
    }
    assert!(isolated::restore_answer(["--other".to_string()]).is_none());
    assert_eq!(
        isolated::restore_answer(["--qa-restore".to_string()]),
        Some(isolated::RESTORE_ANSWER)
    );
    let policy = rightkit_qa_host::PeerPolicy::signed_by(
        rightkit_qa_host::SigningIdentity::MacTeamId("ABCDEFGHIJ".into()),
    )
    .or_signed_by(rightkit_qa_host::SigningIdentity::WindowsCommonName(
        "Example".into(),
    ));
    assert_eq!(policy.signers().len(), 2);
    assert!(rightkit_qa_host::PeerPolicy::default().signers().is_empty());
    println!("rightkit-qa-host registry consumer: no-session and isolation checks passed");
}
