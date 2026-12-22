use rightkit_qa_host::{enter, Launch, QaApp};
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
    assert!(matches!(enter::<Sample>(), Launch::Plain));
    assert!(!folder().exists());
    println!("rightkit-qa-host consumer: ok");
}
