//! A file the user chose in the app reaching an agent's export folder.
use super::*;
use crate::draft_files::{self, TOTAL_MAX};
use crate::export::ScanVerdict;
use crate::import_file::{check_agent, decode, import, ImportError};

fn clean(_: &Path) -> ScanVerdict {
    ScanVerdict::Clean
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

#[test]
fn only_a_paired_active_drafting_agent_can_be_given_a_file() {
    let w = world();
    // Read only (the pairing default).
    assert_eq!(
        w.acc.raw(|c| check_agent(c, &w.agent_id)),
        Err(ImportError::ReadOnly)
    );
    set_profile(&w, Profile::Draft);
    assert_eq!(w.acc.raw(|c| check_agent(c, &w.agent_id)), Ok(()));
    set_profile(&w, Profile::SendWithApproval);
    assert_eq!(w.acc.raw(|c| check_agent(c, &w.agent_id)), Ok(()));
    // An id the registry does not know, including path-shaped ones.
    for id in ["nobody", "", "../x", "a/b"] {
        assert_eq!(
            w.acc.raw(|c| check_agent(c, id)),
            Err(ImportError::NoAgent),
            "{id:?}"
        );
    }
    w.acc.raw(|c| registry::revoke(c, &w.agent_id).unwrap());
    assert_eq!(
        w.acc.raw(|c| check_agent(c, &w.agent_id)),
        Err(ImportError::NoAgent)
    );
}

#[test]
fn the_file_gets_a_neutral_name_and_the_agent_can_attach_it_by_that_name() {
    let tmp = TempDir::new("import");
    let root = tmp.0.join("agent-exports");
    let got = import(&root, "ag1", "My Secret Plans.PDF", b"%PDF-1", &clean).unwrap();
    assert_eq!(got.name, "attachment-1.pdf");
    assert_eq!(got.size, 6);
    assert!(!got.extension_blocked);
    let second = import(&root, "ag1", "x.txt", b"hi", &clean).unwrap();
    assert_eq!(second.name, "attachment-2.txt");
    // Nothing of the original name reached the disk.
    for e in std::fs::read_dir(root.join("ag1")).unwrap() {
        let n = e.unwrap().file_name().to_string_lossy().into_owned();
        assert!(n.starts_with("attachment-"), "{n}");
    }
    // The draft code accepts the bare name and reads the same bytes.
    let names = draft_files::names(&json!({"attachments": [got.name.clone()]})).unwrap();
    let files = draft_files::load(&root, "ag1", &names).unwrap();
    assert_eq!(files[0].data, b"%PDF-1");
    assert_eq!(files[0].mime, "application/pdf");
}

#[test]
fn a_type_that_can_run_code_is_stored_blocked_and_cannot_be_attached() {
    let tmp = TempDir::new("import");
    let root = tmp.0.join("agent-exports");
    for raw in ["setup.exe", "run.ps1", "page.html", "a.b c"] {
        let got = import(&root, "ag1", raw, b"MZ", &clean).unwrap();
        assert!(got.extension_blocked, "{raw}");
        assert!(got.name.ends_with(".blocked"), "{}", got.name);
        assert!(
            draft_files::names(&json!({"attachments": [got.name]})).is_err(),
            "{raw}"
        );
    }
    // A trailing dot is dropped (the way Windows reads it), so the file is stored with no
    // extension, never as an executable type.
    let got = import(&root, "ag1", "noext.", b"MZ", &clean).unwrap();
    assert!(!got.extension_blocked);
    assert!(!got.name.contains('.'), "{}", got.name);
}

#[test]
fn a_path_style_name_cannot_steer_where_the_file_goes() {
    let tmp = TempDir::new("import");
    let root = tmp.0.join("agent-exports");
    for raw in [
        r"..\..\evil.pdf",
        "../../evil.pdf",
        r"C:\x\evil.pdf",
        "evil.pdf:stream",
        "con.pdf",
    ] {
        let got = import(&root, "ag1", raw, b"data", &clean);
        if let Ok(g) = got {
            assert!(g.name.starts_with("attachment-"), "{}", g.name);
        }
    }
    // Everything landed inside the agent's folder and nothing beside it.
    assert_eq!(entries(&root), 1);
    assert_eq!(entries(&tmp.0), 1);
    // An agent id that is not a plain component is refused.
    for id in ["", "..", "a/b", r"a\b", "a:b"] {
        assert_eq!(
            import(&root, id, "a.pdf", b"x", &clean),
            Err(ImportError::Failed),
            "{id:?}"
        );
    }
}

#[test]
fn empty_and_oversized_files_are_refused_and_leave_nothing() {
    let tmp = TempDir::new("import");
    let root = tmp.0.join("agent-exports");
    assert_eq!(
        import(&root, "ag1", "a.pdf", b"", &clean),
        Err(ImportError::Empty)
    );
    let big = vec![0u8; TOTAL_MAX as usize + 1];
    assert_eq!(
        import(&root, "ag1", "a.pdf", &big, &clean),
        Err(ImportError::TooLarge)
    );
    assert_eq!(entries(&root.join("ag1")), 0);
    // Exactly the draft total is accepted.
    let edge = vec![1u8; TOTAL_MAX as usize];
    assert!(import(&root, "ag1", "a.pdf", &edge, &clean).is_ok());
}

#[test]
fn the_encoded_value_is_bounded_before_it_is_decoded() {
    assert_eq!(
        decode(&"A".repeat(30 * 1024 * 1024)),
        Err(ImportError::TooLarge)
    );
    assert_eq!(decode("not base64 !!"), Err(ImportError::Encoding));
    assert_eq!(decode("aGVsbG8=").unwrap(), b"hello");
}

#[test]
fn a_scan_that_flags_or_cannot_finish_removes_the_file() {
    let tmp = TempDir::new("import");
    let root = tmp.0.join("agent-exports");
    assert_eq!(
        import(&root, "ag1", "a.pdf", b"x", &|_| ScanVerdict::Threat),
        Err(ImportError::Blocked)
    );
    assert_eq!(
        import(&root, "ag1", "a.pdf", b"x", &|_| ScanVerdict::Incomplete),
        Err(ImportError::ScanIncomplete)
    );
    assert_eq!(entries(&root.join("ag1")), 0);
}
