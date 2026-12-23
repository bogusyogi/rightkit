//! `attach_file`: an agent may attach a file only through an approval card that shows the exact
//! absolute path and the size in bytes. Nothing is read before the click; the file is read only
//! if its size and time still match the card.

use super::*;
use crate::approval::{self, DecisionView};
use crate::approval_request::DECLINED_MESSAGE;
use crate::attach_path::{self, AttachSummary, FsFiles};
use crate::gate::Handled;

const MARKER: &str = "PATH-MARKER-77";

fn set(s: &Sw, m: Result<FileMeta, FileError>) {
    *s.files.meta.lock().unwrap() = m;
}

/// (stats, reads, stores) asked of the fake disk so far.
fn touched(s: &Sw) -> (usize, usize, usize) {
    (
        s.files.stats.load(Ordering::SeqCst),
        s.files.reads.load(Ordering::SeqCst),
        s.files.stores.lock().unwrap().len(),
    )
}

fn path_of(name: &str) -> String {
    std::env::temp_dir()
        .join(MARKER)
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn path() -> String {
    path_of("report.txt")
}

fn ask(s: &Sw, p: &str) -> Handled {
    s.call(
        &s.w.key,
        "attach_file",
        json!({"account": ALLOWED, "path": p}),
    )
}

fn request(s: &Sw) -> String {
    request_for(s, &path())
}

fn request_for(s: &Sw, p: &str) -> String {
    let v = ask(s, p).result.expect("attach_file is accepted");
    assert_eq!(v["status"], "approval_pending");
    assert_eq!(v["kind"], "attach");
    v["approval_id"].as_str().unwrap().to_string()
}

fn failed_with(d: &DecisionView, reason: &str) {
    assert_eq!(d.status, "failed");
    assert_eq!(d.reason.as_deref(), Some(reason));
}

#[test]
fn the_card_shows_the_exact_path_and_size() {
    let s = sender();
    let id = request(&s);
    let card = approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).unwrap();
    assert_eq!(card.kind, "attach");
    assert_eq!(
        card.attach,
        Some(AttachSummary {
            path: path(),
            size: 11
        })
    );
    assert_eq!(card.content_hash.len(), 64);
    assert!(card.to.is_empty() && card.body.is_empty() && card.thread.is_none());
    // The card read metadata only.
    assert_eq!(touched(&s).1, 0);
    // The queue lists it without content.
    let list = approval::pending(&s.w.acc, &s.clock).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, "attach");
}

#[test]
fn nothing_is_read_before_approval() {
    let s = sender();
    let id = request(&s);
    // The request itself touched no file: not even a stat.
    assert_eq!(touched(&s), (0, 0, 0));
    let hash = s.card_hash(&id);
    // A denial, and an expiry, still read nothing.
    s.deny(&id).unwrap();
    let late = s.approve(&id, &hash).unwrap();
    assert_eq!(late.status, "denied");
    assert_eq!((touched(&s).1, touched(&s).2), (0, 0));
    let second = request_for(&s, &path_of("other.txt"));
    let hash2 = s.card_hash(&second);
    s.clock.advance(16 * 60 * 1000);
    assert_eq!(s.approve(&second, &hash2).unwrap().status, "denied");
    assert_eq!((touched(&s).1, touched(&s).2), (0, 0));
    assert_eq!(
        s.status(&second).unwrap_err(),
        AgentError::ApprovalDenied("timeout")
    );
}

#[test]
fn approval_reads_and_stores_the_file_once() {
    let s = sender();
    let id = request(&s);
    let hash = s.card_hash(&id);
    let done = s.approve(&id, &hash).unwrap();
    assert_eq!(done.status, "attached");
    assert_eq!((touched(&s).1, touched(&s).2), (1, 1));
    let stored = s.files.stores.lock().unwrap()[0].clone();
    assert_eq!(stored, (s.w.agent_id.clone(), path(), 11));
    let status = s.status(&id).unwrap();
    assert_eq!(status["status"], "attached");
    assert_eq!(status["attachment"], "attachment-1.txt");
    // A second click reads nothing more.
    let again = s.approve(&id, &hash).unwrap();
    assert_eq!(again.status, "attached");
    assert_eq!((touched(&s).1, touched(&s).2), (1, 1));
}

#[test]
fn a_file_changed_after_the_card_is_refused() {
    for changed in [
        FileMeta { size: 12, ..SHOWN },
        FileMeta {
            mtime_ms: 2_000,
            ..SHOWN
        },
        FileMeta {
            file_id: [8; 32],
            ..SHOWN
        },
    ] {
        let s = sender();
        let id = request(&s);
        let hash = s.card_hash(&id);
        set(&s, Ok(changed));
        failed_with(&s.approve(&id, &hash).unwrap(), "file_changed");
        assert_eq!((touched(&s).1, touched(&s).2), (0, 0), "{changed:?}");
        assert_eq!(
            s.status(&id).unwrap_err(),
            AgentError::AttachmentFailed("file_changed")
        );
    }
}

#[test]
fn a_file_that_changes_between_the_check_and_the_read_is_refused() {
    let s = sender();
    let id = request(&s);
    let hash = s.card_hash(&id);
    // `stat` still agrees with the card; the read finds something else.
    struct Racy(FakeFiles);
    impl AttachFiles for Racy {
        fn stat(&self, p: &str) -> Result<FileMeta, FileError> {
            self.0.stat(p)
        }
        fn read(&self, _p: &str, _e: FileMeta) -> Result<Vec<u8>, FileError> {
            Err(FileError::Changed)
        }
        fn store(&self, a: &str, p: &str, b: &[u8]) -> Result<Imported, ImportError> {
            self.0.store(a, p, b)
        }
    }
    let racy = Racy(FakeFiles::new());
    let done =
        approval::approve(&s.w.acc, &s.mailer, &s.trasher, &racy, &s.clock, &id, &hash).unwrap();
    failed_with(&done, "file_changed");
    assert!(racy.0.stores.lock().unwrap().is_empty());
}

#[test]
fn a_hash_the_card_never_showed_is_refused() {
    let s = sender();
    let id = request(&s);
    failed_with(&s.approve(&id, "anything").unwrap(), "file_changed");
    assert_eq!((touched(&s).1, touched(&s).2), (0, 0));
}

#[test]
fn a_missing_or_oversize_file_is_refused() {
    let s = sender();
    let id = request(&s);
    let hash = s.card_hash(&id);
    set(&s, Err(FileError::Missing));
    failed_with(&s.approve(&id, &hash).unwrap(), "file_missing");
    assert!(approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).is_err());
    assert_eq!((touched(&s).1, touched(&s).2), (0, 0));
    let t = sender();
    let id = request(&t);
    set(
        &t,
        Ok(FileMeta {
            size: crate::draft_files::TOTAL_MAX + 1,
            ..SHOWN
        }),
    );
    let big = t.card_hash(&id);
    failed_with(&t.approve(&id, &big).unwrap(), "file_too_large");
    assert_eq!((touched(&t).1, touched(&t).2), (0, 0));
}

#[test]
fn only_an_absolute_plain_path_is_accepted_and_the_profile_is_checked() {
    let s = sender();
    let ok = std::env::temp_dir()
        .join("x.txt")
        .to_string_lossy()
        .into_owned();
    let required = "`path` is required (a string of 1 to 1024 characters)";
    let relative = "`path` must be an absolute path";
    let network = "network and device paths are not accepted";
    for (p, want) in [
        ("report.txt", relative),
        ("relative/report.txt", relative),
        ("", required),
        ("\\\\server\\share\\a.txt", network),
        ("//server/share/a.txt", network),
    ] {
        assert_eq!(ask(&s, p).result.unwrap_err(), bad(want), "{p}");
    }
    let dots = format!("{}/../x.txt", std::env::temp_dir().display());
    assert_eq!(
        ask(&s, &dots).result.unwrap_err(),
        bad("`path` must name a file, without `..`")
    );
    let extra = json!({"account": ALLOWED, "path": ok, "name": "x"});
    assert_eq!(
        s.call(&s.w.key, "attach_file", extra).result.unwrap_err(),
        bad("unknown parameter `name`")
    );
    assert!(approval::pending(&s.w.acc, &s.clock).unwrap().is_empty());
    set_profile(&s.w, Profile::ReadOnly);
    assert_eq!(
        ask(&s, &ok).result.unwrap_err(),
        AgentError::ForbiddenProfile
    );
    assert_eq!(s.approvals(), 0);
    assert_eq!(touched(&s), (0, 0, 0));
    // A draft-profile agent may ask; nothing happens without the click.
    set_profile(&s.w, Profile::Draft);
    assert_eq!(code(&ask(&s, &ok).result), "ok");
    assert_eq!(touched(&s), (0, 0, 0));
}

#[test]
fn the_same_request_returns_the_same_approval_and_a_denial_blocks_a_repeat() {
    let s = sender();
    let id = request(&s);
    assert_eq!(request(&s), id);
    s.deny(&id).unwrap();
    assert_eq!(
        ask(&s, &path()).result.unwrap_err(),
        AgentError::Quota(DECLINED_MESSAGE)
    );
    assert_eq!(s.approvals(), 1);
    assert_eq!(touched(&s), (0, 0, 0));
}

#[test]
fn the_audit_log_never_holds_the_path() {
    let s = sender();
    let id = request(&s);
    let hash = s.card_hash(&id);
    s.approve(&id, &hash).unwrap();
    let rows = s.audit();
    assert!(rows.iter().any(|r| r.method == "attach"));
    for r in &rows {
        let all = format!("{:?}{:?}", r.detail, r.outcome);
        assert!(!all.contains(MARKER), "{all}");
    }
}

#[test]
fn the_binding_covers_account_agent_path_size_time_and_identity() {
    let m = SHOWN;
    let base = attach_path::binding("a", "g", "/p", m);
    assert_eq!(base, attach_path::binding("a", "g", "/p", m));
    for other in [
        attach_path::binding("b", "g", "/p", m),
        attach_path::binding("a", "h", "/p", m),
        attach_path::binding("a", "g", "/q", m),
        attach_path::binding("a", "g", "/p", FileMeta { size: 12, ..m }),
        attach_path::binding("a", "g", "/p", FileMeta { mtime_ms: 2, ..m }),
        attach_path::binding(
            "a",
            "g",
            "/p",
            FileMeta {
                file_id: [8; 32],
                ..m
            },
        ),
    ] {
        assert_ne!(base, other);
    }
}

#[test]
fn real_files_are_read_only_while_they_match_the_card() {
    let tmp = TempDir::new("attachfs");
    let root = tmp.0.clone();
    let file = root.join("a.txt");
    std::fs::write(&file, b"hello world").unwrap();
    let p = file.to_string_lossy().into_owned();
    let fs = FsFiles::new(root.join("agent-exports"));
    let shown = fs.stat(&p).unwrap();
    assert_eq!(shown.size, 11);
    assert_eq!(fs.read(&p, shown).unwrap(), b"hello world");
    // Different size: refused.
    std::fs::write(&file, b"hello world!").unwrap();
    assert_eq!(fs.read(&p, shown), Err(FileError::Changed));
    // Same size, new content and time: refused.
    std::fs::write(&file, b"HELLO WORLD").unwrap();
    set_mtime(
        &file,
        std::time::SystemTime::now() + Duration::from_secs(60),
    );
    assert_eq!(fs.read(&p, shown), Err(FileError::Changed));
    // A folder and a missing file are not plain files.
    assert_eq!(fs.stat(&root.to_string_lossy()), Err(FileError::NotPlain));
    let gone = root.join("gone.txt").to_string_lossy().into_owned();
    assert_eq!(fs.stat(&gone), Err(FileError::Missing));
}

/// A directory link: a symlink on unix, a junction on Windows (no privilege).
fn dir_link(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
    }
}

fn set_mtime(p: &Path, t: std::time::SystemTime) {
    let h = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    h.set_modified(t).unwrap();
}

#[test]
fn a_parent_folder_swapped_for_a_link_after_the_card_is_refused() {
    let tmp = TempDir::new("attachswap");
    let root = tmp.0.clone();
    let (real, other) = (root.join("real"), root.join("other"));
    std::fs::create_dir_all(&real).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(real.join("f.txt"), b"hello world").unwrap();
    std::fs::write(other.join("f.txt"), b"HELLO WORLD").unwrap();
    let when = std::fs::metadata(real.join("f.txt"))
        .unwrap()
        .modified()
        .unwrap();
    set_mtime(&other.join("f.txt"), when);
    let p = real.join("f.txt").to_string_lossy().into_owned();
    let fs = FsFiles::new(root.join("agent-exports"));
    let shown = fs.stat(&p).unwrap();
    // After the card: the folder is moved away and a link takes its name, so
    // the same path now reaches a file with the same size and time.
    std::fs::rename(&real, root.join("real-moved")).unwrap();
    dir_link(&real, &other);
    assert_eq!(fs.read(&p, shown), Err(FileError::Changed));
    // A card made through the link is refused too.
    assert_eq!(fs.stat(&p), Err(FileError::NotPlain));
}

#[test]
fn a_link_in_the_final_position_is_refused_at_card_time() {
    let tmp = TempDir::new("attachlink");
    let root = tmp.0.clone();
    std::fs::write(root.join("real.txt"), b"hello world").unwrap();
    let link = root.join("link.txt");
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("real.txt"), &link).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(root.join("real.txt"), &link).is_err() {
        eprintln!("skipped: file symlinks need privilege on this machine");
        return;
    }
    let fs = FsFiles::new(root.join("agent-exports"));
    assert_eq!(fs.stat(&link.to_string_lossy()), Err(FileError::NotPlain));
}

#[test]
fn a_different_file_with_the_same_size_and_time_is_refused() {
    let tmp = TempDir::new("attachsame");
    let root = tmp.0.clone();
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    std::fs::write(&a, b"hello world").unwrap();
    std::fs::write(&b, b"HELLO WORLD").unwrap();
    set_mtime(&b, std::fs::metadata(&a).unwrap().modified().unwrap());
    let p = a.to_string_lossy().into_owned();
    let fs = FsFiles::new(root.join("agent-exports"));
    let shown = fs.stat(&p).unwrap();
    assert_eq!(fs.read(&p, shown).unwrap(), b"hello world");
    // Another file now owns the name: same size, same time, new identity.
    std::fs::remove_file(&a).unwrap();
    std::fs::rename(&b, &a).unwrap();
    let now = fs.stat(&p).unwrap();
    assert_eq!((now.size, now.mtime_ms), (shown.size, shown.mtime_ms));
    assert_ne!(now.file_id, shown.file_id);
    assert_eq!(fs.read(&p, shown), Err(FileError::Changed));
}
