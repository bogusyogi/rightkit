//! Registration tests. They use temporary folders only, never the real home. The Windows registry test runs under a
//! throwaway key that it removes. Tests return `Result` and never panic.

use std::error::Error;
use std::fmt::Debug;
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use super::*;

type TestResult = Result<(), Box<dyn Error>>;

const HOST_NAME: &str = "com.example.vault";
const CHROME_ORIGIN: &str = "chrome-extension://bcdefghijklmnopabcdefghijklmnopa/";
const FIREFOX_ID: &str = "tester@right-test.invalid";
const LOCKDOWN: &str = "vault.test.lockdown";

fn ensure(condition: bool, what: &str) -> TestResult {
    if condition {
        Ok(())
    } else {
        Err(what.into())
    }
}

fn ensure_eq<T: PartialEq + Debug>(actual: T, expected: T, what: &str) -> TestResult {
    if actual == expected {
        Ok(())
    } else {
        Err(format!("{what}: expected {expected:?}, got {actual:?}").into())
    }
}

fn ensure_err<T: Debug>(
    result: Result<T, RegisterError>,
    expected: RegisterError,
    what: &str,
) -> TestResult {
    match result {
        Err(actual) => ensure_eq(actual, expected, what),
        Ok(value) => Err(format!("{what}: expected {expected:?}, got Ok({value:?})").into()),
    }
}

fn outcome_of(report: &Report, target: BrowserTarget) -> Option<Outcome> {
    report
        .iter()
        .find(|(browser, _)| *browser == target)
        .map(|(_, outcome)| *outcome)
}

fn ensure_all(report: &Report, expected: Outcome, what: &str) -> TestResult {
    for target in BrowserTarget::ALL {
        ensure_eq(outcome_of(report, target), Some(expected), what)?;
    }
    Ok(())
}

fn unique(tag: &str) -> Result<String, Box<dyn Error>> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    Ok(format!(
        "native-host-register-{tag}-{}-{nanos}",
        process::id()
    ))
}

/// A temporary folder under the system temp folder, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Result<Scratch, Box<dyn Error>> {
        let path = env::temp_dir().join(unique(tag)?);
        fs::create_dir_all(&path)?;
        Ok(Scratch(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn chromium_json(origins: &[&str]) -> String {
    json!({
        "name": HOST_NAME,
        "description": "test host",
        "path": "/unused/host",
        "type": "stdio",
        "allowed_origins": origins,
        "rightkit_lockdown": {"service": "svc-test", "app": "app-test", "method": LOCKDOWN}
    })
    .to_string()
}

fn firefox_json(ids: &[&str]) -> String {
    json!({
        "name": HOST_NAME,
        "description": "test host",
        "path": "/unused/host",
        "type": "stdio",
        "allowed_extensions": ids,
        "rightkit_lockdown": {"service": "svc-test", "app": "app-test", "method": LOCKDOWN}
    })
    .to_string()
}

fn write_bundle(dir: &Path, chromium: Option<String>, firefox: Option<String>) -> TestResult {
    fs::create_dir_all(dir)?;
    if let Some(text) = chromium {
        fs::write(dir.join(chromium_manifest_file(HOST_NAME)), text)?;
    }
    if let Some(text) = firefox {
        fs::write(dir.join(firefox_manifest_file(HOST_NAME)), text)?;
    }
    Ok(())
}

/// A bundle with one valid manifest per family, in `scratch/bundle`.
fn good_bundle(scratch: &Scratch) -> Result<PathBuf, Box<dyn Error>> {
    let source = scratch.path().join("bundle");
    write_bundle(
        &source,
        Some(chromium_json(&[CHROME_ORIGIN])),
        Some(firefox_json(&[FIREFOX_ID])),
    )?;
    Ok(source)
}

fn make_host(scratch: &Scratch) -> Result<PathBuf, Box<dyn Error>> {
    let path = scratch.path().join("host-bin");
    fs::write(&path, b"not a real host")?;
    Ok(path)
}

fn locations(root: &Path) -> Locations {
    Locations {
        chromium_root: root.join("config"),
        firefox_root: root.join("home"),
        manifest_dir: root.join("manifests"),
        registry_root: DEFAULT_REGISTRY_ROOT.to_string(),
    }
}

fn file_for(loc: &Locations, target: BrowserTarget) -> Result<PathBuf, Box<dyn Error>> {
    let slots = plan(loc, HOST_NAME)?;
    slots
        .into_iter()
        .find(|(browser, _)| *browser == target)
        .map(|(_, slot)| slot.file)
        .ok_or_else(|| "no slot for the browser".into())
}

#[cfg(not(windows))]
fn json_file(path: &Path) -> Result<serde_json::Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

/// Create the profile folder of every browser except `skip`, as a browser install would have.
#[cfg(not(windows))]
fn make_profiles(loc: &Locations, skip: Option<BrowserTarget>) -> TestResult {
    for target in BrowserTarget::ALL {
        if Some(target) == skip {
            continue;
        }
        fs::create_dir_all(profile_dir(target, loc))?;
    }
    Ok(())
}

/// No manifest file exists for any browser under `loc`.
#[cfg(not(windows))]
fn nothing_written(loc: &Locations) -> TestResult {
    for target in BrowserTarget::ALL {
        ensure(
            !file_for(loc, target)?.exists(),
            "a manifest was written after a refused install",
        )?;
    }
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn install_writes_both_families_with_path_replaced_and_lockdown_kept() -> TestResult {
    let scratch = Scratch::new("happy")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;

    ensure_all(
        &status(HOST_NAME, &host, &loc)?,
        Outcome::Absent,
        "status before install",
    )?;

    let report = install(HOST_NAME, &source, &host, &loc)?;
    ensure_all(&report, Outcome::Written, "install")?;

    let host_text = host.to_str().ok_or("host path is not text")?;
    let lockdown = json!({"service": "svc-test", "app": "app-test", "method": LOCKDOWN});

    let chrome = json_file(&file_for(&loc, BrowserTarget::Chrome)?)?;
    ensure_eq(
        chrome.get("path").and_then(|v| v.as_str()),
        Some(host_text),
        "chrome path",
    )?;
    ensure_eq(
        chrome.get("name").and_then(|v| v.as_str()),
        Some(HOST_NAME),
        "chrome name",
    )?;
    ensure_eq(
        chrome.get("rightkit_lockdown").cloned(),
        Some(lockdown.clone()),
        "chrome lockdown kept",
    )?;
    ensure_eq(
        chrome.get("allowed_origins").cloned(),
        Some(json!([CHROME_ORIGIN])),
        "chrome origins kept",
    )?;

    let firefox = json_file(&file_for(&loc, BrowserTarget::Firefox)?)?;
    ensure_eq(
        firefox.get("path").and_then(|v| v.as_str()),
        Some(host_text),
        "firefox path",
    )?;
    ensure_eq(
        firefox.get("rightkit_lockdown").cloned(),
        Some(lockdown),
        "firefox lockdown kept",
    )?;
    ensure_eq(
        firefox.get("allowed_extensions").cloned(),
        Some(json!([FIREFOX_ID])),
        "firefox ids kept",
    )?;

    ensure_all(
        &status(HOST_NAME, &host, &loc)?,
        Outcome::Present,
        "status after install",
    )?;
    ensure_all(
        &uninstall(HOST_NAME, &host, &loc)?,
        Outcome::Removed,
        "uninstall",
    )?;
    ensure(
        !file_for(&loc, BrowserTarget::Chrome)?.exists(),
        "chrome manifest removed",
    )?;
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn missing_browser_profile_is_skipped_and_never_created() -> TestResult {
    let scratch = Scratch::new("skip")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, Some(BrowserTarget::Chrome))?;

    let report = install(HOST_NAME, &source, &host, &loc)?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Chrome),
        Some(Outcome::Skipped),
        "chrome skipped",
    )?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Chromium),
        Some(Outcome::Written),
        "chromium written",
    )?;
    ensure(
        !profile_dir(BrowserTarget::Chrome, &loc).exists(),
        "chrome profile folder was created",
    )?;
    ensure(
        !file_for(&loc, BrowserTarget::Chrome)?.exists(),
        "chrome manifest written without a profile",
    )?;
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn bundle_with_one_family_marks_the_other_not_bundled() -> TestResult {
    let scratch = Scratch::new("one-family")?;
    let source = scratch.path().join("bundle");
    write_bundle(&source, Some(chromium_json(&[CHROME_ORIGIN])), None)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;

    let report = install(HOST_NAME, &source, &host, &loc)?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Firefox),
        Some(Outcome::NotBundled),
        "firefox not bundled",
    )?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Edge),
        Some(Outcome::Written),
        "edge written",
    )?;
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn no_bundled_manifest_is_an_error() -> TestResult {
    let scratch = Scratch::new("none")?;
    let source = scratch.path().join("bundle");
    fs::create_dir_all(&source)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;

    ensure_err(
        install(HOST_NAME, &source, &host, &loc),
        RegisterError::NoManifest,
        "no manifest",
    )?;
    nothing_written(&loc)
}

#[cfg(not(windows))]
#[test]
fn wildcard_placeholder_and_empty_allowlists_write_nothing() -> TestResult {
    let scratch = Scratch::new("bad-manifests")?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;
    let source = scratch.path().join("bundle");

    write_bundle(
        &source,
        Some(chromium_json(&["chrome-extension://*/"])),
        Some(firefox_json(&[FIREFOX_ID])),
    )?;
    ensure_err(
        install(HOST_NAME, &source, &host, &loc),
        RegisterError::Manifest(IdentityError::BadManifest),
        "wildcard origin",
    )?;
    nothing_written(&loc)?;

    let all_a = format!("chrome-extension://{}/", "a".repeat(32));
    write_bundle(
        &source,
        Some(chromium_json(&[all_a.as_str()])),
        Some(firefox_json(&[FIREFOX_ID])),
    )?;
    ensure_err(
        install(HOST_NAME, &source, &host, &loc),
        RegisterError::PlaceholderId,
        "placeholder chromium id",
    )?;
    nothing_written(&loc)?;

    write_bundle(
        &source,
        Some(chromium_json(&[CHROME_ORIGIN])),
        Some(firefox_json(&["example@example.org"])),
    )?;
    ensure_err(
        install(HOST_NAME, &source, &host, &loc),
        RegisterError::PlaceholderId,
        "placeholder firefox id",
    )?;
    nothing_written(&loc)?;

    write_bundle(&source, Some(chromium_json(&[])), None)?;
    ensure_err(
        install(HOST_NAME, &source, &host, &loc),
        RegisterError::Manifest(IdentityError::EmptyAllowlist),
        "empty allowlist",
    )?;
    nothing_written(&loc)
}

#[test]
fn bad_host_names_are_refused_and_the_real_one_is_accepted() -> TestResult {
    let scratch = Scratch::new("names")?;
    let loc = locations(scratch.path());
    ensure(valid_name(HOST_NAME), "the host name must be valid")?;
    for name in [
        "",
        "Upper.case",
        "com..vault",
        ".leading",
        "trailing.",
        "a/b",
        "sp ace",
    ] {
        ensure_err(plan(&loc, name).map(|_| ()), RegisterError::BadName, name)?;
    }
    Ok(())
}

#[test]
fn relative_missing_or_directory_host_paths_are_refused() -> TestResult {
    let scratch = Scratch::new("host-paths")?;
    let source = good_bundle(&scratch)?;
    let loc = locations(scratch.path());
    ensure_err(
        install(HOST_NAME, &source, Path::new("relative/host"), &loc),
        RegisterError::HostNotAbsolute,
        "relative host",
    )?;
    ensure_err(
        install(
            HOST_NAME,
            &source,
            &scratch.path().join("missing-host"),
            &loc,
        ),
        RegisterError::HostNotFile,
        "missing host",
    )?;
    ensure_err(
        install(HOST_NAME, &source, scratch.path(), &loc),
        RegisterError::HostNotFile,
        "directory as host",
    )?;
    ensure_err(
        uninstall(HOST_NAME, Path::new("relative/host"), &loc),
        RegisterError::HostNotAbsolute,
        "relative uninstall",
    )
}

#[cfg(not(windows))]
#[test]
fn uninstall_leaves_foreign_manifests_alone() -> TestResult {
    let scratch = Scratch::new("foreign")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;
    ensure_all(
        &install(HOST_NAME, &source, &host, &loc)?,
        Outcome::Written,
        "install",
    )?;

    let chrome_file = file_for(&loc, BrowserTarget::Chrome)?;
    let other_host = json!({"name": HOST_NAME, "path": "/someone/else/host"}).to_string();
    fs::write(&chrome_file, &other_host)?;
    let firefox_file = file_for(&loc, BrowserTarget::Firefox)?;
    let other_name = json!({"name": "other.host", "path": host.to_str()}).to_string();
    fs::write(&firefox_file, &other_name)?;

    let report = uninstall(HOST_NAME, &host, &loc)?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Chrome),
        Some(Outcome::Foreign),
        "foreign path left",
    )?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Firefox),
        Some(Outcome::Foreign),
        "foreign name left",
    )?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Chromium),
        Some(Outcome::Removed),
        "ours removed",
    )?;
    ensure_eq(
        fs::read_to_string(&chrome_file)?,
        other_host,
        "foreign chrome file unchanged",
    )?;
    ensure_eq(
        fs::read_to_string(&firefox_file)?,
        other_name,
        "foreign firefox file unchanged",
    )
}

#[cfg(unix)]
#[test]
fn symlink_target_is_refused_before_any_write() -> TestResult {
    let scratch = Scratch::new("symlink")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;

    let chrome_file = file_for(&loc, BrowserTarget::Chrome)?;
    let folder = chrome_file.parent().ok_or("manifest has no folder")?;
    fs::create_dir_all(folder)?;
    let decoy = scratch.path().join("decoy.json");
    fs::write(&decoy, "decoy")?;
    std::os::unix::fs::symlink(&decoy, &chrome_file)?;

    ensure_err(
        install(HOST_NAME, &source, &host, &loc),
        RegisterError::SymlinkTarget,
        "symlink target",
    )?;
    ensure_eq(
        fs::read_to_string(&decoy)?,
        "decoy".to_string(),
        "decoy untouched",
    )?;
    ensure(
        !file_for(&loc, BrowserTarget::Chromium)?.exists(),
        "another browser was written",
    )?;
    ensure(
        !file_for(&loc, BrowserTarget::Firefox)?.exists(),
        "firefox was written",
    )
}

#[cfg(not(windows))]
#[test]
fn install_leaves_another_program_alone_and_replaces_a_moved_one() -> TestResult {
    let scratch = Scratch::new("install-foreign")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;
    ensure_all(
        &install(HOST_NAME, &source, &host, &loc)?,
        Outcome::Written,
        "install",
    )?;

    // Another program that exists, and one that is gone.
    let other = scratch.path().join("other-host");
    fs::write(&other, "other")?;
    let chrome_file = file_for(&loc, BrowserTarget::Chrome)?;
    let taken = json!({"name": HOST_NAME, "path": other.to_str()}).to_string();
    fs::write(&chrome_file, &taken)?;
    let edge_file = file_for(&loc, BrowserTarget::Edge)?;
    let gone = scratch.path().join("moved-away");
    let stale = json!({"name": HOST_NAME, "path": gone.to_str()}).to_string();
    fs::write(&edge_file, stale)?;

    let report = install(HOST_NAME, &source, &host, &loc)?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Chrome),
        Some(Outcome::Foreign),
        "another program's entry",
    )?;
    ensure_eq(
        fs::read_to_string(&chrome_file)?,
        taken,
        "another program's file unchanged",
    )?;
    ensure_eq(
        outcome_of(&report, BrowserTarget::Edge),
        Some(Outcome::Written),
        "an entry whose program is gone",
    )?;
    ensure_eq(
        outcome_of(&status(HOST_NAME, &host, &loc)?, BrowserTarget::Edge),
        Some(Outcome::Present),
        "the moved entry now ours",
    )
}

#[cfg(unix)]
#[test]
fn one_browser_that_cannot_be_written_does_not_stop_the_others() -> TestResult {
    let scratch = Scratch::new("partial")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;
    // A plain file where Chrome's manifest folder belongs.
    let chrome_file = file_for(&loc, BrowserTarget::Chrome)?;
    let folder = chrome_file.parent().ok_or("manifest has no folder")?;
    fs::write(folder, "in the way")?;

    let report = install(HOST_NAME, &source, &host, &loc);
    match report {
        Ok(report) => {
            ensure_eq(
                outcome_of(&report, BrowserTarget::Chrome),
                Some(Outcome::Failed),
                "the blocked browser",
            )?;
            ensure_eq(
                outcome_of(&report, BrowserTarget::Firefox),
                Some(Outcome::Written),
                "the last browser",
            )
        }
        // The check before any write may already refuse it; then nothing was written.
        Err(_) => ensure(
            !file_for(&loc, BrowserTarget::Firefox)?.exists(),
            "a refused install wrote a file",
        ),
    }
}

#[cfg(not(windows))]
#[test]
fn second_install_is_idempotent_and_leaves_no_temporary_file() -> TestResult {
    let scratch = Scratch::new("idempotent")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;

    ensure_all(
        &install(HOST_NAME, &source, &host, &loc)?,
        Outcome::Written,
        "first install",
    )?;
    let chrome_file = file_for(&loc, BrowserTarget::Chrome)?;
    let first = fs::read(&chrome_file)?;
    ensure_all(
        &install(HOST_NAME, &source, &host, &loc)?,
        Outcome::Written,
        "second install",
    )?;
    ensure_eq(
        fs::read(&chrome_file)?,
        first,
        "same bytes after a second install",
    )?;

    let folder = chrome_file.parent().ok_or("manifest has no folder")?;
    for entry in fs::read_dir(folder)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        ensure(!name.ends_with(".tmp"), "a temporary file was left behind")?;
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn manifest_files_are_mode_0644() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let scratch = Scratch::new("mode")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let loc = locations(scratch.path());
    make_profiles(&loc, None)?;
    ensure_all(
        &install(HOST_NAME, &source, &host, &loc)?,
        Outcome::Written,
        "install",
    )?;

    let mode = fs::metadata(file_for(&loc, BrowserTarget::Chrome)?)?
        .permissions()
        .mode();
    ensure_eq(mode & 0o777, 0o644, "manifest mode")
}

#[cfg(windows)]
struct RegistryCleanup(String);

#[cfg(windows)]
impl Drop for RegistryCleanup {
    fn drop(&mut self) {
        if registry::delete_tree(&self.0).is_err() {
            eprintln!("the test registry key was left behind");
        }
    }
}

#[cfg(windows)]
#[test]
fn registry_install_and_uninstall_under_a_throwaway_key() -> TestResult {
    let scratch = Scratch::new("registry")?;
    let source = good_bundle(&scratch)?;
    let host = make_host(&scratch)?;
    let root = format!("Software\\{}", unique("registry-key")?);
    let _cleanup = RegistryCleanup(root.clone());
    let loc = Locations {
        chromium_root: PathBuf::new(),
        firefox_root: PathBuf::new(),
        manifest_dir: scratch.path().join("manifests"),
        registry_root: root.clone(),
    };

    ensure_all(
        &install(HOST_NAME, &source, &host, &loc)?,
        Outcome::Written,
        "install",
    )?;
    let chrome_file = file_for(&loc, BrowserTarget::Chrome)?;
    let firefox_file = file_for(&loc, BrowserTarget::Firefox)?;
    ensure(
        firefox_file
            .to_str()
            .is_some_and(|text| text.ends_with(".firefox.json")),
        "firefox manifest name differs on windows",
    )?;
    let subkey = format!("{root}\\Google\\Chrome\\NativeMessagingHosts\\{HOST_NAME}");
    ensure_eq(
        registry::get_default(&subkey)?,
        chrome_file.to_str().map(str::to_string),
        "default value",
    )?;

    ensure_all(
        &status(HOST_NAME, &host, &loc)?,
        Outcome::Present,
        "status after install",
    )?;
    ensure_all(
        &uninstall(HOST_NAME, &host, &loc)?,
        Outcome::Removed,
        "uninstall",
    )?;
    ensure_eq(registry::get_default(&subkey)?, None, "value removed")?;
    ensure(!chrome_file.exists(), "chrome manifest removed")
}

#[test]
fn installed_manifest_names_match_the_browser_family() -> TestResult {
    let scratch = Scratch::new("names-of-files")?;
    let loc = locations(scratch.path());
    let chrome = file_for(&loc, BrowserTarget::Chrome)?;
    let firefox = file_for(&loc, BrowserTarget::Firefox)?;
    ensure(chrome.file_name().is_some(), "chrome file has a name")?;
    if cfg!(windows) {
        ensure(
            firefox.to_string_lossy().ends_with(".firefox.json"),
            "firefox file on windows",
        )
    } else {
        ensure(
            firefox
                .to_string_lossy()
                .ends_with(&format!("{HOST_NAME}.json")),
            "firefox file name",
        )
    }
}

#[test]
fn a_packaged_mac_app_keeps_its_manifests_in_resources() -> TestResult {
    use crate::identity::manifest_dir;
    ensure_eq(
        manifest_dir(Path::new("/Applications/Some.app/Contents/MacOS")),
        PathBuf::from("/Applications/Some.app/Contents/Resources"),
        "bundle",
    )?;
    ensure_eq(
        manifest_dir(Path::new("/opt/some/MacOS")),
        PathBuf::from("/opt/some/MacOS"),
        "plain folder",
    )
}
