//! Command-line registration tests: real files in temporary folders, never the real home. Tests return `Result` and
//! never panic.

use std::error::Error;
use std::fmt::Debug;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::identity::{load_allowlist, load_lockdown};

type TestResult = Result<(), Box<dyn Error>>;

const HOST_NAME: &str = "com.example.vault";
const CHROME_ID: &str = "bcdefghijklmnopabcdefghijklmnopa";
const SECOND_ID: &str = "ponmlkjihgfedcbaponmlkjihgfedcba";
const FIREFOX_ID: &str = "tester@right-test.invalid";

const REGISTRATION: Registration<'static> = Registration {
    host_name: HOST_NAME,
    description: "test host",
    lockdown: Some(LockdownNames {
        service: "svc-test",
        app: "app-test",
        method: "vault.test.lockdown",
    }),
};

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

/// A temporary folder holding `bin/host` (mode 0755) and the places of an empty user.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Result<Scratch, Box<dyn Error>> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::env::temp_dir().join(format!(
            "native-host-cli-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(path.join("bin"))?;
        let scratch = Scratch(path);
        fs::write(scratch.host(), b"not a real host")?;
        set_mode(&scratch.host(), 0o755)?;
        Ok(scratch)
    }

    fn host(&self) -> PathBuf {
        self.0.join("bin").join("host")
    }

    fn locations(&self) -> Locations {
        Locations {
            chromium_root: self.0.join("config"),
            firefox_root: self.0.join("home"),
            manifest_dir: self.0.join("manifests"),
            registry_root: "Software".to_string(),
        }
    }

    /// The five browser manifests, then the two files beside the host.
    fn files(&self) -> Result<Vec<PathBuf>, Box<dyn Error>> {
        let mut files: Vec<PathBuf> = plan(&self.locations(), HOST_NAME)?
            .into_iter()
            .map(|(_, slot)| slot.file)
            .collect();
        let (chromium, firefox) = beside(&self.0.join("bin"), HOST_NAME);
        files.extend([chromium, firefox]);
        Ok(files)
    }

    fn present(&self) -> Result<Vec<bool>, Box<dyn Error>> {
        Ok(self.files()?.iter().map(|file| exists(file)).collect())
    }

    fn call(&self, args: &[&str]) -> Result<Vec<Entry>, CommandError> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        execute(&parse(&args)?, &REGISTRATION, &self.locations())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

fn text(path: &Path) -> Result<&str, Box<dyn Error>> {
    path.to_str().ok_or_else(|| "path is not text".into())
}

fn json_file(path: &Path) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

/// The call is refused with `expected`, exit code 2, and nothing is written.
fn refused(scratch: &Scratch, args: &[&str], expected: CommandError) -> TestResult {
    let what = format!("{args:?}");
    ensure_eq(expected.exit_code(), 2, &what)?;
    ensure_eq(scratch.call(args).err(), Some(expected), &what)?;
    ensure(
        !scratch.present()?.contains(&true),
        "a refusal wrote a file",
    )
}

#[test]
fn bad_arguments_are_usage_refusals() -> TestResult {
    let scratch = Scratch::new("usage")?;
    let host = scratch.host();
    let host = text(&host)?;
    for args in [
        &["--bogus"][..],
        &["--host"],
        &["--chrome-id"],
        &["--firefox-id"],
        &[],
        &["--chrome-id", CHROME_ID],
        &["--host", "", "--chrome-id", CHROME_ID],
        &["--status"],
        &["--host", host, "--status", "--uninstall"],
    ] {
        refused(&scratch, args, CommandError::Usage)?;
    }
    Ok(())
}

#[test]
fn ids_outside_their_character_sets_are_refused() -> TestResult {
    let scratch = Scratch::new("ids")?;
    let host = scratch.host();
    let host = text(&host)?;
    let upper = CHROME_ID.to_uppercase();
    let past_p = "q".repeat(32);
    let long = format!("{CHROME_ID}a");
    for id in ["", "*", upper.as_str(), past_p.as_str(), long.as_str()] {
        refused(
            &scratch,
            &["--host", host, "--chrome-id", id],
            CommandError::ChromeId,
        )?;
    }
    for id in ["", "a b@x", "a\"b", "a/b", "a*"] {
        refused(
            &scratch,
            &["--host", host, "--firefox-id", id],
            CommandError::FirefoxId,
        )?;
    }
    refused(&scratch, &["--host", host], CommandError::NoIds)?;
    let mut many = vec!["--host", host];
    for _ in 0..=MAX_ENTRIES {
        many.extend(["--chrome-id", CHROME_ID]);
    }
    refused(&scratch, &many, CommandError::TooManyIds)
}

#[test]
fn bad_host_paths_are_refused() -> TestResult {
    let scratch = Scratch::new("host")?;
    let dir = scratch.0.join("bin");
    let plain = dir.join("plain");
    fs::write(&plain, "x")?;
    set_mode(&plain, 0o644)?;
    let missing = dir.join("missing");
    let not_absolute = CommandError::Register(RegisterError::HostNotAbsolute);
    for (host, expected) in [
        ("bin/host", not_absolute),
        ("/opt/a b/host", CommandError::HostCharacters),
        ("/opt/a\"b/host", CommandError::HostCharacters),
        (text(&plain)?, CommandError::HostNotExecutable),
        (text(&missing)?, CommandError::HostNotExecutable),
        (text(&dir)?, CommandError::HostNotExecutable),
    ] {
        refused(
            &scratch,
            &["--host", host, "--chrome-id", CHROME_ID],
            expected,
        )?;
    }
    Ok(())
}

#[test]
fn a_host_folder_that_cannot_be_written_is_refused() -> TestResult {
    let scratch = Scratch::new("readonly")?;
    let dir = scratch.0.join("bin");
    set_mode(&dir, 0o555)?;
    // The superuser can write anyway, so there is nothing to refuse.
    if writable(&dir) {
        return Ok(set_mode(&dir, 0o755)?);
    }
    let host = scratch.host();
    let result = refused(
        &scratch,
        &["--host", text(&host)?, "--chrome-id", CHROME_ID],
        CommandError::HostFolderNotWritable,
    );
    set_mode(&dir, 0o755)?;
    result
}

#[test]
fn a_linked_host_gets_its_allowlist_beside_the_real_file() -> TestResult {
    let scratch = Scratch::new("link")?;
    let link = scratch.0.join("host-link");
    symlink(scratch.host(), &link)?;
    scratch.call(&["--host", text(&link)?, "--chrome-id", CHROME_ID])?;

    let (chromium, _) = beside(&scratch.0.join("bin"), HOST_NAME);
    ensure_eq(
        json_file(&chromium)?.get("path").and_then(Value::as_str),
        Some(text(&link)?),
        "path stays as given",
    )?;
    ensure(
        !exists(&beside(&scratch.0, HOST_NAME).0),
        "written beside the link",
    )
}

#[test]
fn a_link_into_a_folder_with_a_space_is_refused() -> TestResult {
    let scratch = Scratch::new("space")?;
    let spaced = scratch.0.join("a b");
    fs::create_dir_all(&spaced)?;
    fs::copy(scratch.host(), spaced.join("host"))?;
    let link = scratch.0.join("clean");
    symlink(spaced.join("host"), &link)?;
    refused(
        &scratch,
        &["--host", text(&link)?, "--chrome-id", CHROME_ID],
        CommandError::ResolvedHostCharacters,
    )
}

#[test]
fn install_writes_every_browser_and_the_files_the_host_accepts() -> TestResult {
    let scratch = Scratch::new("install")?;
    let host = scratch.host();
    // No browser profile exists: the folders are created.
    let entries = scratch.call(&[
        "--host",
        text(&host)?,
        "--chrome-id",
        CHROME_ID,
        "--chrome-id",
        SECOND_ID,
        "--firefox-id",
        "first@right-test.invalid",
        "--firefox-id",
        FIREFOX_ID,
    ])?;
    ensure_eq(entries.len(), 7, "entries")?;
    ensure(
        entries.iter().all(|e| e.outcome == Outcome::Written),
        "all written",
    )?;
    for file in scratch.files()? {
        let manifest = json_file(&file)?;
        ensure_eq(
            manifest.get("path").and_then(Value::as_str),
            Some(text(&host)?),
            "path",
        )?;
        ensure_eq(
            manifest.get("type").and_then(Value::as_str),
            Some("stdio"),
            "type",
        )?;
        ensure_eq(
            manifest.get("description").and_then(Value::as_str),
            Some("test host"),
            "description",
        )?;
        ensure_eq(
            fs::metadata(&file)?.permissions().mode() & 0o777,
            0o644,
            "mode",
        )?;
    }
    let dir = scratch.0.join("bin");
    let allowlist = load_allowlist(&dir, HOST_NAME)?;
    ensure_eq(
        allowlist.chromium_ids().to_vec(),
        vec![CHROME_ID.to_string(), SECOND_ID.to_string()],
        "chromium ids",
    )?;
    ensure_eq(
        allowlist.firefox_ids().to_vec(),
        vec![FIREFOX_ID.to_string()],
        "the last firefox id",
    )?;
    ensure_eq(
        load_lockdown(&dir, HOST_NAME)?,
        LockdownTarget::new("svc-test", "app-test", "vault.test.lockdown"),
        "lockdown",
    )?;
    ensure_eq(fs::read_dir(&dir)?.count(), 3, "no temporary or probe left")
}

#[test]
fn a_later_install_replaces_entries_and_removes_the_omitted_family() -> TestResult {
    let scratch = Scratch::new("stale")?;
    let host = scratch.host();
    let host = text(&host)?;
    scratch.call(&["--host", host, "--firefox-id", FIREFOX_ID])?;
    ensure_eq(
        scratch.present()?,
        vec![false, false, false, false, true, false, true],
        "firefox only",
    )?;
    let chrome = scratch.files()?.remove(0);
    fs::create_dir_all(chrome.parent().ok_or("no folder")?)?;
    fs::write(&chrome, "{\"name\":\"other\",\"path\":\"/someone/else\"}")?;

    scratch.call(&["--host", host, "--chrome-id", CHROME_ID])?;
    ensure_eq(
        scratch.present()?,
        vec![true, true, true, true, false, true, false],
        "chromium only",
    )?;
    ensure_eq(
        json_file(&chrome)?.get("path").and_then(Value::as_str),
        Some(host),
        "replaced",
    )
}

#[test]
fn a_symlink_target_is_refused_before_any_write() -> TestResult {
    let scratch = Scratch::new("symlink")?;
    let decoy = scratch.0.join("decoy");
    fs::write(&decoy, "decoy")?;
    let firefox_beside = beside(&scratch.0.join("bin"), HOST_NAME).1;
    symlink(&decoy, &firefox_beside)?;
    let host = scratch.host();
    let done = scratch.call(&[
        "--host",
        text(&host)?,
        "--chrome-id",
        CHROME_ID,
        "--firefox-id",
        FIREFOX_ID,
    ]);
    ensure_eq(
        done.err(),
        Some(CommandError::File {
            path: scratch
                .0
                .canonicalize()?
                .join("bin")
                .join(firefox_beside.file_name().ok_or("no name")?),
            error: RegisterError::SymlinkTarget,
        }),
        "refusal",
    )?;
    ensure_eq(fs::read_to_string(&decoy)?, "decoy".to_string(), "decoy")?;
    ensure(!exists(&scratch.files()?.remove(0)), "chrome was written")
}

#[test]
fn a_write_that_fails_exits_1() -> TestResult {
    let scratch = Scratch::new("fails")?;
    // A plain file where the XDG config folder belongs.
    fs::write(scratch.0.join("config"), "in the way")?;
    let host = scratch.host();
    let done = scratch.call(&["--host", text(&host)?, "--chrome-id", CHROME_ID]);
    ensure_eq(done.err().map(|e| e.exit_code()), Some(1), "exit code")
}

#[test]
fn status_reports_and_changes_nothing() -> TestResult {
    let scratch = Scratch::new("status")?;
    let host = scratch.host();
    let host = text(&host)?;
    let outcomes = |entries: Vec<Entry>| entries.into_iter().map(|e| e.outcome).collect::<Vec<_>>();
    ensure_eq(
        outcomes(scratch.call(&["--host", host, "--status"])?),
        vec![Outcome::Absent; 7],
        "before",
    )?;
    ensure(!scratch.present()?.contains(&true), "status wrote")?;
    scratch.call(&[
        "--host",
        host,
        "--chrome-id",
        CHROME_ID,
        "--firefox-id",
        FIREFOX_ID,
    ])?;
    ensure_eq(
        outcomes(scratch.call(&["--host", host, "--status"])?),
        vec![Outcome::Present; 7],
        "after",
    )?;
    ensure_eq(
        outcomes(scratch.call(&["--host", "/elsewhere-host", "--status"])?)
            .first()
            .copied(),
        Some(Outcome::Foreign),
        "another host",
    )
}

#[test]
fn uninstall_with_a_host_removes_everything_even_after_the_host_is_gone() -> TestResult {
    let scratch = Scratch::new("uninstall")?;
    let host = scratch.host();
    let host = text(&host)?;
    scratch.call(&[
        "--host",
        host,
        "--chrome-id",
        CHROME_ID,
        "--firefox-id",
        FIREFOX_ID,
    ])?;
    fs::remove_file(scratch.host())?;
    let entries = scratch.call(&["--host", host, "--uninstall"])?;
    ensure_eq(entries.len(), 7, "entries")?;
    ensure(
        entries.iter().all(|e| e.outcome == Outcome::Removed),
        "all removed",
    )?;
    ensure(!scratch.present()?.contains(&true), "left behind")?;
    // Again, with nothing there.
    ensure(
        scratch.call(&["--host", host, "--uninstall"]).is_ok(),
        "repeat",
    )
}

#[test]
fn uninstall_without_a_host_keeps_the_files_beside_it() -> TestResult {
    let scratch = Scratch::new("no-host")?;
    let host = scratch.host();
    scratch.call(&[
        "--host",
        text(&host)?,
        "--chrome-id",
        CHROME_ID,
        "--firefox-id",
        FIREFOX_ID,
    ])?;
    scratch.call(&["--uninstall"])?;
    ensure_eq(
        scratch.present()?,
        vec![false, false, false, false, false, true, true],
        "browser manifests only",
    )
}

#[test]
fn uninstall_with_a_refused_host_still_removes_the_browser_manifests() -> TestResult {
    let scratch = Scratch::new("bad-uninstall")?;
    let host = scratch.host();
    let host = text(&host)?;
    for (bad, expected) in [
        (
            "relative",
            CommandError::Register(RegisterError::HostNotAbsolute),
        ),
        ("/a b", CommandError::HostCharacters),
        ("/no-such-folder/host", CommandError::Unresolved),
    ] {
        scratch.call(&["--host", host, "--chrome-id", CHROME_ID])?;
        ensure_eq(
            scratch.call(&["--host", bad, "--uninstall"]).err(),
            Some(expected),
            bad,
        )?;
        ensure_eq(
            scratch.present()?,
            vec![false, false, false, false, false, true, false],
            bad,
        )?;
    }
    Ok(())
}

#[test]
fn the_host_name_and_lockdown_come_from_the_caller() -> TestResult {
    let scratch = Scratch::new("name")?;
    let host = scratch.host();
    let request = parse(&[
        "--host".to_string(),
        text(&host)?.to_string(),
        "--chrome-id".to_string(),
        CHROME_ID.to_string(),
    ])?;
    let other = Registration {
        host_name: "test.right.other",
        description: "other",
        lockdown: None,
    };
    execute(&request, &other, &scratch.locations())?;
    let written = json_file(&beside(&scratch.0.join("bin"), "test.right.other").0)?;
    ensure_eq(
        written.get("name").and_then(Value::as_str),
        Some("test.right.other"),
        "name",
    )?;
    ensure(written.get("rightkit_lockdown").is_none(), "no lockdown")?;

    let bad_name = Registration {
        host_name: "../x",
        ..other
    };
    ensure_eq(
        execute(&request, &bad_name, &scratch.locations()).err(),
        Some(CommandError::Register(RegisterError::BadName)),
        "bad name",
    )?;
    let bad_lockdown = Registration {
        lockdown: Some(LockdownNames {
            service: "a b",
            app: "a",
            method: "m",
        }),
        ..other
    };
    ensure_eq(
        execute(&request, &bad_lockdown, &scratch.locations()).err(),
        Some(CommandError::Lockdown),
        "bad lockdown",
    )
}

#[cfg(not(target_os = "macos"))]
#[test]
fn linux_places_are_the_browsers_own() -> TestResult {
    use super::super::config_home;

    let home = Path::new("/home/u");
    ensure_eq(
        config_home(home, Some(PathBuf::from("/x/cfg"))),
        PathBuf::from("/x/cfg"),
        "absolute XDG_CONFIG_HOME",
    )?;
    for ignored in [None, Some(PathBuf::from("rel")), Some(PathBuf::new())] {
        ensure_eq(
            config_home(home, ignored),
            PathBuf::from("/home/u/.config"),
            "default",
        )?;
    }
    let locations = Locations {
        chromium_root: PathBuf::from("/c"),
        firefox_root: PathBuf::from("/h"),
        manifest_dir: PathBuf::from("/m"),
        registry_root: "Software".to_string(),
    };
    let files: Vec<PathBuf> = plan(&locations, "test.host")?
        .into_iter()
        .map(|(_, slot)| slot.file)
        .collect();
    let expected = [
        "/c/google-chrome/NativeMessagingHosts/test.host.json",
        "/c/chromium/NativeMessagingHosts/test.host.json",
        "/c/BraveSoftware/Brave-Browser/NativeMessagingHosts/test.host.json",
        "/c/microsoft-edge/NativeMessagingHosts/test.host.json",
        "/h/.mozilla/native-messaging-hosts/test.host.json",
    ];
    ensure_eq(files, expected.map(PathBuf::from).to_vec(), "folders")
}
