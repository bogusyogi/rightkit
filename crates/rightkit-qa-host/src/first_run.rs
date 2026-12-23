//! A first run: the app starts on a new folder and a new credential scope. Nothing of the owner's is
//! moved, renamed, emptied, opened or listed, so there is no snapshot, no guard and no restore.
//!
//! This path never calls `use_production_data`, `data_key`, `ready`, `newest_work`,
//! `recovery_folder` or `hold_single_instance`, and a failure ends the process instead of starting
//! the app another way.
use crate::{session, Launch, OwnerSession, QaApp};
use rightkit_fs::{canonicalize_plain, remove_tree, write_private_file, RemoveOptions};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// Set by the tester to the folder this session creates and the app runs on.
pub const ENV: &str = "RIGHTKIT_QA_FIRST_RUN";
/// A tester looks for these bytes in the dev program before it starts it, so a program without this
/// path is never started for a first run; a session prints them into its log.
const MARKER: &str = "rightkit-qa-host:first-run:v1";
/// Marks a folder that a first run created: only such a folder is ever deleted.
const MARKER_FILE: &str = ".rightkit-qa-first-run";

/// Every launch of the dev program while [`ENV`] is set. Only the three session commands do
/// anything; no argument list leads to the owner's data.
pub fn enter<A: QaApp>(args: &[String], folder: &Path) -> Launch {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["--qa-session"] => match begin::<A>(folder) {
            Ok(session) => Launch::Session(session),
            Err(reason) => crate::refuse::<A>(&reason),
        },
        ["--qa-restore"] => {
            let kept = discard::<A>(folder).err();
            let report = serde_json::json!({
                "verified": true,
                "restored": "nothing: this session ran on a throwaway folder",
                "throwaway": folder,
                "kept": kept,
            });
            println!("{report}");
            std::process::exit(0)
        }
        ["--qa-restart"] => {
            let report =
                serde_json::json!({"restart": false, "error": "a first run cannot restart"});
            println!("{report}");
            std::process::exit(1)
        }
        _ => crate::refuse::<A>("a first run takes only the session commands"),
    }
}

fn begin<A: QaApp>(folder: &Path) -> Result<OwnerSession, String> {
    session::refuse_if_running::<A>()?;
    claim::<A>(folder)?;
    let session = rightkit_control::admit_dev_entry()?;
    eprintln!("{MARKER}");
    Ok(session)
}

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

fn plain(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
}

/// Creates the folder, hands it to the app and checks where the app says its data now is.
fn claim<A: QaApp>(folder: &Path) -> Result<(), String> {
    if !plain(folder) {
        return Err(format!(
            "not an absolute path without ..: {}",
            folder.display()
        ));
    }
    // Fails when anything is there already, so the folder is this session's own.
    fs::create_dir(folder).map_err(at(folder))?;
    let folder = canonicalize_plain(folder).map_err(at(folder))?;
    write_private_file(&folder.join(MARKER_FILE), MARKER.as_bytes()).map_err(|e| e.to_string())?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    let scope = format!(
        "rightkit-qa-first-run-{}-{}",
        std::process::id(),
        now.as_nanos()
    );
    A::use_throwaway_data(&folder, &scope)?;
    check_inside(&A::data_roots(), &folder)
}

/// Every root must lie inside `folder`, also through links. A root outside is refused from its text
/// alone, so a real folder is not looked at.
fn check_inside(roots: &[PathBuf], folder: &Path) -> Result<(), String> {
    if roots.is_empty() {
        return Err("the app reports no data root".to_string());
    }
    for root in roots {
        let outside = || {
            format!(
                "a data root is outside the throwaway folder: {}",
                root.display()
            )
        };
        if !plain(root) {
            return Err(outside());
        }
        let mut path = folder.to_path_buf();
        for part in root
            .strip_prefix(folder)
            .map_err(|_| outside())?
            .components()
        {
            path.push(part);
            match fs::symlink_metadata(&path) {
                Ok(found) if found.file_type().is_symlink() => return Err(outside()),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => return Err(at(&path)(error)),
            }
        }
    }
    Ok(())
}

/// Deletes a first run's folder. `Err` says why it was kept. Links are removed as links.
fn discard<A: QaApp>(folder: &Path) -> Result<(), String> {
    match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(at(folder)(error)),
        Ok(found) if !found.is_dir() => return Err("it is not a real folder".to_string()),
        Ok(_) => {}
    }
    let marker = folder.join(MARKER_FILE);
    if !plain(folder) || fs::read(&marker).ok().as_deref() != Some(MARKER.as_bytes()) {
        return Err("it is not a folder that a first run made".to_string());
    }
    // A program that still writes would leave a half-deleted folder.
    for program in std::iter::once(&A::DEV_PROGRAM).chain(A::HELPERS) {
        if !session::processes(program)?.is_empty() {
            return Err(format!("{program} is still running"));
        }
    }
    let report = remove_tree(folder, &RemoveOptions::new()).map_err(|e| e.to_string())?;
    if report.retained > 0 {
        return Err(format!("{} entries could not be removed", report.retained));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Only what a first run may call is answered; any other data question fails the test.
    macro_rules! probe {
        ($name:ident, $redirected:ident, $($hook:tt)*) => {
            static $redirected: Mutex<Option<PathBuf>> = Mutex::new(None);
            struct $name;
            impl QaApp for $name {
                const NAME: &'static str = "Probe";
                const LIVE_PROGRAM: &'static str = "rightkit-qa-host-first-run-live";
                const DEV_PROGRAM: &'static str = "rightkit-qa-host-first-run-dev";
                type Instance = ();
                fn use_production_data() {
                    panic!("a first run must not reach the owner's data");
                }
                fn data_roots() -> Vec<PathBuf> {
                    $redirected.lock().unwrap().clone().into_iter().collect()
                }
                fn recovery_folder() -> PathBuf {
                    panic!("a first run has no journal")
                }
                fn data_key() -> Result<String, String> {
                    panic!("a first run reads no key")
                }
                fn newest_work(_root: &Path) -> Option<i64> {
                    panic!("a first run reads no work")
                }
                fn hold_single_instance() -> Result<(), String> {
                    panic!("a first run holds no instance")
                }
                $($hook)*
            }
        };
    }

    probe!(
        Redirects,
        REDIRECTED,
        fn use_throwaway_data(folder: &Path, scope: &str) -> Result<(), String> {
            assert!(scope.starts_with("rightkit-qa-first-run-"));
            *REDIRECTED.lock().unwrap() = Some(folder.join("data"));
            Ok(())
        }
    );
    probe!(CannotRedirect, NEVER,);
    probe!(
        ReportsElsewhere,
        ELSEWHERE,
        fn use_throwaway_data(folder: &Path, _scope: &str) -> Result<(), String> {
            let beside = folder.parent().ok_or("no parent")?.join("owner");
            *ELSEWHERE.lock().unwrap() = Some(beside);
            Ok(())
        }
    );

    #[test]
    fn a_first_run_gets_a_new_folder_and_only_that_is_deleted() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("app");
        claim::<Redirects>(&folder).unwrap();
        fs::create_dir(folder.join("data")).unwrap();
        fs::write(folder.join("data/made"), b"session").unwrap();
        assert!(claim::<Redirects>(&folder).is_err());
        discard::<Redirects>(&folder).unwrap();
        assert!(!folder.exists() && root.path().exists());
        discard::<Redirects>(&folder).unwrap();
    }

    #[test]
    fn an_app_that_cannot_redirect_everything_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let default = claim::<CannotRedirect>(&root.path().join("one"));
        assert_eq!(
            default.err().as_deref(),
            Some("this app cannot start on another folder")
        );
        assert!(claim::<ReportsElsewhere>(&root.path().join("two")).is_err());
        assert!(claim::<Redirects>(Path::new("relative")).is_err());
    }

    #[test]
    fn a_folder_no_first_run_made_is_kept() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("kept"), b"owner").unwrap();
        assert!(discard::<Redirects>(root.path()).is_err());
        assert_eq!(fs::read(root.path().join("kept")).unwrap(), b"owner");
    }

    #[test]
    fn a_root_must_stay_inside_by_its_text() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        assert!(check_inside(&[folder.join("data/deep")], folder).is_ok());
        assert!(check_inside(&[], folder).is_err());
        assert!(check_inside(&[folder.join("../owner")], folder).is_err());
        let one_outside = [folder.join("data"), folder.with_file_name("owner")];
        assert!(check_inside(&one_outside, folder).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_neither_a_root_nor_followed_by_the_delete() {
        let root = tempfile::tempdir().unwrap();
        let owner = root.path().join("owner");
        fs::create_dir(&owner).unwrap();
        fs::write(owner.join("kept"), b"owner").unwrap();
        let folder = root.path().join("app");
        claim::<Redirects>(&folder).unwrap();
        std::os::unix::fs::symlink(&owner, folder.join("data")).unwrap();
        let folder = canonicalize_plain(&folder).unwrap();
        assert!(check_inside(&[folder.join("data/inner")], &folder).is_err());
        discard::<Redirects>(&folder).unwrap();
        assert_eq!(fs::read(owner.join("kept")).unwrap(), b"owner");
    }
}
