//! A process that was never handed an app data root never resolves the real per-user folder.

use crate::injected_root::AppDataRoot;
use crate::mode::AppId;

#[test]
fn an_uninjected_root_stays_inside_the_temp_dir() {
    static ROOT: AppDataRoot = AppDataRoot::new(
        AppId::new("ExampleRestoredApp").without_org(),
        "example-data",
        "Example",
    );
    let root = ROOT.uninjected();
    assert!(root.starts_with(std::env::temp_dir()), "{}", root.display());
    assert_ne!(root, ROOT.production());
}
