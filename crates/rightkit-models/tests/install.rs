use rightkit_models::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

struct Server {
    base: String,
    /// "METHOD path range?" log of every request.
    log: Arc<Mutex<Vec<String>>>,
}

/// Local HTTP server: strong ETag, Range support; `truncate_first` paths send
/// only half the body on their first un-ranged request, then drop the socket.
fn serve(routes: HashMap<String, Vec<u8>>, truncate_first: Vec<String>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let log2 = log.clone();
    let truncated = Arc::new(Mutex::new(Vec::<String>::new()));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (routes, log, truncated, trunc) = (
                routes.clone(),
                log2.clone(),
                truncated.clone(),
                truncate_first.clone(),
            );
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut range = None;
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = v.trim().trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                log.lock().unwrap().push(format!("{path} range={range:?}"));
                let mut out = stream;
                let Some(body) = routes.get(&path) else {
                    let _ = out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                    return;
                };
                let etag = format!("\"{}\"", &sha(body)[..16]);
                let total = body.len();
                match range {
                    Some(start) if start < total => {
                        let _ = write!(out, "HTTP/1.1 206 Partial Content\r\nETag: {etag}\r\nContent-Range: bytes {start}-{}/{total}\r\nContent-Length: {}\r\n\r\n", total - 1, total - start);
                        let _ = out.write_all(&body[start..]);
                    }
                    _ => {
                        let _ = write!(
                            out,
                            "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: {total}\r\n\r\n"
                        );
                        let first =
                            trunc.contains(&path) && !truncated.lock().unwrap().contains(&path);
                        if first {
                            truncated.lock().unwrap().push(path.clone());
                            let _ = out.write_all(&body[..total / 2]);
                        } else {
                            let _ = out.write_all(body);
                        }
                    }
                }
            });
        }
    });
    Server { base, log }
}

fn tar_gz(wrapper: &str, member: &str, data: &[u8]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_gnu();
    h.set_size(data.len() as u64);
    h.set_mode(0o644);
    h.set_cksum();
    tar.append_data(&mut h, format!("{wrapper}/{member}"), data)
        .unwrap();
    let raw = tar.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&raw).unwrap();
    gz.finish().unwrap()
}

fn blob(seed: u8, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn file(path: &str, url: String, data: &[u8]) -> FileSpec {
    FileSpec {
        path: path.into(),
        url,
        mirrors: vec![],
        bytes: Some(data.len() as u64),
        sha256: Some(sha(data)),
        platforms: vec![],
        extract: None,
        installed_bytes: None,
        installed_sha256: None,
        shared: None,
    }
}

struct Fixture {
    server: Server,
    spec: ModelSpec,
    v1: Vec<u8>,
    v2: Vec<u8>,
    lib: Vec<u8>,
}

fn fixture() -> Fixture {
    let v1 = blob(1, 300_000);
    let v2 = blob(2, 200_000);
    let lib = blob(9, 5_000);
    let archive = tar_gz("pkg-1.0", "lib/runtime.bin", &lib);
    let other_os = blob(7, 1_000);
    let mut routes = HashMap::new();
    routes.insert("/v1.bin".into(), v1.clone());
    routes.insert("/v2.bin".into(), v2.clone());
    routes.insert("/pkg.tgz".into(), archive.clone());
    routes.insert("/other.bin".into(), other_os.clone());
    let server = serve(routes, vec!["/v1.bin".into()]);
    let u = |p: &str| format!("{}{p}", server.base);

    let mut runtime = file("runtime.bin", u("/pkg.tgz"), &archive);
    runtime.extract = Some(Extract::Member("pkg-1.0/lib/runtime.bin".into()));
    runtime.installed_bytes = Some(lib.len() as u64);
    runtime.installed_sha256 = Some(sha(&lib));
    let mut foreign = file("other.bin", u("/other.bin"), &other_os);
    // Foreign to whichever host runs the test (unknown tokens like "plan9" never match).
    let other_host = if cfg!(windows) {
        "macos-aarch64"
    } else {
        "windows-x86_64"
    };
    foreign.platforms = vec![other_host.into(), "plan9".into()];

    let spec = ModelSpec::new(
        "demo",
        vec![
            RevisionSpec {
                revision: "1".into(),
                quant: Some("q4".into()),
                files: vec![
                    file("model.bin", u("/v1.bin"), &v1),
                    runtime.clone(),
                    foreign,
                ],
                requirements: Default::default(),
                measured: vec![],
            },
            RevisionSpec {
                revision: "2".into(),
                quant: Some("q4".into()),
                files: vec![file("model.bin", u("/v2.bin"), &v2), runtime],
                requirements: Default::default(),
                measured: vec![],
            },
        ],
    )
    .with_label("Demo");
    Fixture {
        server,
        spec,
        v1,
        v2,
        lib,
    }
}

fn opts(rev: &str) -> InstallOptions {
    InstallOptions {
        revision: Some(rev.into()),
        quant: Some("q4".into()),
        ..Default::default()
    }
}

#[test]
fn install_resume_extract_upgrade_uninstall() {
    let mut fx = fixture();
    // A file only revision 1 has: the upgrade must take it away.
    let old_only = file("old.bin", format!("{}/v2.bin", fx.server.base), &fx.v2);
    fx.spec.revisions[0].files.push(old_only);
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));

    // v1: server truncates the first body; the downloader resumes by Range.
    let mut events = Vec::new();
    let out = store
        .install(&fx.spec, &opts("1"), |e| events.push(e))
        .unwrap();
    assert!(!out.already_installed);
    assert_eq!(std::fs::read(out.dir.join("model.bin")).unwrap(), fx.v1);
    assert_eq!(
        std::fs::read(out.dir.join("runtime.bin")).unwrap(),
        fx.lib,
        "member extracted from archive"
    );
    assert!(
        !out.dir.join("other.bin").exists(),
        "foreign-platform file skipped"
    );
    let log = fx.server.log.lock().unwrap().clone();
    assert!(
        !log.iter().any(|l| l.contains("/other.bin")),
        "foreign file never fetched: {log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l.contains("/v1.bin") && l.contains("range=Some(")),
        "resumed with Range: {log:?}"
    );
    assert!(events
        .iter()
        .any(|e| matches!(e, Event::Progress { overall_total, .. } if *overall_total > 0)));
    assert!(matches!(
        events.last(),
        Some(Event::Activated { previous: None, .. })
    ));
    assert!(store.verify("demo", &out.key, VerifyMode::Full));

    // Re-install is idempotent.
    assert!(
        store
            .install(&fx.spec, &opts("1"), |_| {})
            .unwrap()
            .already_installed
    );

    // The store keeps one revision per model: an upgrade replaces v1 and cleans it up.
    assert!(out.dir.join("old.bin").is_file());
    let mut events = Vec::new();
    let up = store
        .install(&fx.spec, &opts("2"), |e| events.push(e))
        .unwrap();
    assert_eq!(up.previous.as_deref(), Some("1@q4"));
    assert!(events
        .iter()
        .any(|e| matches!(e, Event::Pruned { key } if key == "1@q4")));
    assert!(
        !up.dir.join("old.bin").exists(),
        "revision 1's file is gone"
    );
    assert!(!tmp.path().join(".demo.previous-aside").exists());
    assert_eq!(
        std::fs::read(store.active_dir("demo").unwrap().join("model.bin")).unwrap(),
        fx.v2
    );

    assert!(store.verify("demo", "2@q4", VerifyMode::Full));

    // So there is nothing to roll back to, and a refused rollback changes nothing.
    assert!(!store.verify("demo", "1@q4", VerifyMode::Presence));
    for target in [None, Some("1@q4")] {
        assert_eq!(
            store.rollback("demo", target).unwrap_err().code,
            ErrorCode::NoRollback,
            "{target:?}"
        );
    }
    assert_eq!(store.rollback("demo", Some("2@q4")).unwrap(), "2@q4");
    assert_eq!(
        store.uninstall_revision("demo", "1@q4").unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(store.active_dir("demo").is_some());

    // A corrupted active revision is not served.
    std::fs::write(
        store
            .revision_dir("demo", "2@q4")
            .unwrap()
            .join("model.bin"),
        b"short",
    )
    .unwrap();
    assert!(store.active_dir("demo").is_none());

    // Removing the one revision removes the model.
    store.uninstall_revision("demo", "2@q4").unwrap();
    assert!(store.state("demo").unwrap().active.is_none());
    assert!(!store.model_dir("demo").unwrap().exists());
}

#[test]
fn a_failed_upgrade_leaves_the_installed_revision_loadable() {
    let mut fx = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));
    store.install(&fx.spec, &opts("1"), |_| {}).unwrap();
    let still_loads = |label: &str| {
        let dir = store.active_dir("demo").expect(label);
        assert_eq!(
            std::fs::read(dir.join("model.bin")).unwrap(),
            fx.v1,
            "{label}"
        );
        assert_eq!(
            std::fs::read(dir.join("runtime.bin")).unwrap(),
            fx.lib,
            "{label}"
        );
        assert!(store.verify("demo", "1@q4", VerifyMode::Full), "{label}");
    };

    // The download itself fails: the server has no such file.
    let good_url = std::mem::replace(
        &mut fx.spec.revisions[1].files[0].url,
        format!("{}/gone.bin", fx.server.base),
    );
    assert!(store.install(&fx.spec, &opts("2"), |_| {}).is_err());
    still_loads("missing on the server");

    // The bytes arrive but are not the pinned ones.
    fx.spec.revisions[1].files[0].url = good_url;
    let good_sha = fx.spec.revisions[1].files[0].sha256.replace("0".repeat(64));
    let err = store.install(&fx.spec, &opts("2"), |_| {}).unwrap_err();
    assert_eq!(err.code, ErrorCode::HashMismatch);
    still_loads("wrong bytes");

    // With the right file the same upgrade goes through.
    fx.spec.revisions[1].files[0].sha256 = good_sha;
    store.install(&fx.spec, &opts("2"), |_| {}).unwrap();
    assert!(store.verify("demo", "2@q4", VerifyMode::Full));
}

#[test]
fn pause_keeps_partial_and_next_install_resumes() {
    let fx = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));
    let o = opts("2");
    let pause = o.pause.clone();
    let err = store
        .install(&fx.spec, &o, |e| {
            if let Event::Progress { file_done, .. } = e {
                if file_done > 50_000 {
                    pause.store(true, Ordering::Relaxed);
                }
            }
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Paused);
    assert!(
        store.state("demo").unwrap().active.is_none(),
        "nothing activated"
    );
    let part = tmp
        .path()
        .join(".incoming/demo.staging/2@q4/model.bin.part");
    assert!(
        part.is_file() && part.metadata().unwrap().len() > 0,
        "partial kept"
    );

    store.install(&fx.spec, &opts("2"), |_| {}).unwrap();
    let log = fx.server.log.lock().unwrap().clone();
    assert!(
        log.iter()
            .any(|l| l.contains("/v2.bin") && l.contains("range=Some(")),
        "resumed: {log:?}"
    );
}

#[test]
fn cancel_discards_staging() {
    let fx = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));
    let o = opts("2");
    let cancel = o.cancel.clone();
    let err = store
        .install(&fx.spec, &o, |e| {
            if let Event::Progress { file_done, .. } = e {
                if file_done > 50_000 {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Cancelled);
    assert!(store.state("demo").unwrap().active.is_none());
    assert!(
        !tmp.path().join(".incoming/demo.staging/2@q4").exists(),
        "cancel discards staging and .part files"
    );
    assert!(store.paused("demo").unwrap().is_empty());
}

#[test]
fn bad_hash_and_low_disk_never_activate() {
    let mut fx = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));

    // Disk preflight fails before any network use.
    let before = fx.server.log.lock().unwrap().len();
    let mut o = opts("2");
    o.free_bytes_override = Some(1_000);
    assert_eq!(
        store.install(&fx.spec, &o, |_| {}).unwrap_err().code,
        ErrorCode::DiskSpace
    );
    assert_eq!(fx.server.log.lock().unwrap().len(), before);

    // A pinned hash that does not match the served bytes is rejected.
    fx.spec.revisions[1].files[0].sha256 = Some("0".repeat(64));
    let err = store.install(&fx.spec, &opts("2"), |_| {}).unwrap_err();
    assert_eq!(err.code, ErrorCode::HashMismatch);
    assert!(store.state("demo").unwrap().active.is_none());
    assert!(store.active_dir("demo").is_none());
}

#[test]
fn preflight_asks_for_the_second_copy_of_the_file_being_downloaded() {
    let (small, large) = (blob(3, 100_000), blob(4, 200_000));
    let mut routes = HashMap::new();
    routes.insert("/small.bin".into(), small.clone());
    routes.insert("/large.bin".into(), large.clone());
    let server = serve(routes, vec![]);
    let spec = ModelSpec::new(
        "demo",
        vec![RevisionSpec {
            revision: "1".into(),
            quant: Some("q4".into()),
            files: vec![
                file("small.bin", format!("{}/small.bin", server.base), &small),
                file("large.bin", format!("{}/large.bin", server.base), &large),
            ],
            requirements: Default::default(),
            measured: vec![],
        }],
    )
    .with_label("Demo");
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));

    // The small file stays (100k) while the large one is on disk twice (400k).
    let mut o = opts("1");
    o.free_bytes_override = Some(499_999);
    assert_eq!(
        store.install(&spec, &o, |_| {}).unwrap_err().code,
        ErrorCode::DiskSpace
    );
    assert!(server.log.lock().unwrap().is_empty());
    o.free_bytes_override = Some(500_000);
    store.install(&spec, &o, |_| {}).unwrap();
}

#[test]
fn a_killed_downloads_temp_is_never_installed_and_does_not_outlive_an_upgrade() {
    let fx = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));
    let plant = |path: std::path::PathBuf| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"half a model").unwrap();
        path
    };
    // The names a killed process leaves beside `model.bin`.
    let temp = ".model.bin.rktmp-4242-0-1a2b-0";

    let staging = tmp.path().join(".incoming/demo.staging");
    plant(staging.join("1@q4").join(temp));
    let out = store.install(&fx.spec, &opts("1"), |_| {}).unwrap();
    assert!(!out.dir.join(temp).exists(), "installed with the model");

    // One already carried into the entry, one in an older revision's staging.
    let carried = plant(out.dir.join(temp));
    let stale = plant(staging.join("0@q4").join(temp));
    let part = plant(staging.join("0@q4/model.bin.part"));
    // Not this crate's: another file's temp, and a name that only holds the marker.
    let others = plant(out.dir.join(".notes.rktmp-4242-0-1a2b-0"));
    let lookalike = plant(out.dir.join(".model.bin.rktmp-1-final"));

    let up = store.install(&fx.spec, &opts("2"), |_| {}).unwrap();
    assert!(!carried.exists() && !up.dir.join(temp).exists());
    assert!(!stale.exists());
    assert!(part.exists(), "a resumable partial stays");
    assert!(up.dir.join(others.file_name().unwrap()).exists());
    assert!(up.dir.join(lookalike.file_name().unwrap()).exists());
}

#[test]
fn hostile_ids_and_keys_cannot_leave_the_store_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("models");
    let victim = tmp.path().join("other");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("precious.txt"), b"keep").unwrap();
    let store = local(Store::new(&root, "test-app"));

    for bad in [
        "../other", "..", ".", "", "a/b", "a\\b", "/abs", "C:", "x.lock", ".hidden", "trail.",
        "CON", "a\0b",
    ] {
        assert!(
            store.uninstall(bad).is_err(),
            "uninstall({bad:?}) must be rejected"
        );
        assert!(
            store.model_dir(bad).is_err(),
            "model_dir({bad:?}) must be rejected"
        );
        assert_eq!(store.state(bad).unwrap_err().code, ErrorCode::InvalidSpec);
    }
    for bad in ["../x", "..", "a/b", "", "UPPER", "a@b@c", "_zz", ".x"] {
        assert!(
            store.revision_dir("demo", bad).is_err(),
            "key {bad:?} must be rejected"
        );
        assert!(store.uninstall_revision("demo", bad).is_err());
        assert!(!store.verify("demo", bad, VerifyMode::Presence));
    }
    // A hostile manifest id never reaches the filesystem.
    let mut fx = fixture();
    fx.spec.id = "../other".into();
    assert_eq!(
        store
            .install(&fx.spec, &opts("1"), |_| {})
            .unwrap_err()
            .code,
        ErrorCode::InvalidSpec
    );
    assert_eq!(std::fs::read(victim.join("precious.txt")).unwrap(), b"keep");
}

#[test]
fn revision_keys_are_injective() {
    let key = |r: &str, q: Option<&str>| {
        RevisionSpec {
            revision: r.into(),
            quant: q.map(String::from),
            files: vec![],
            requirements: Default::default(),
            measured: vec![],
        }
        .checked_key()
    };
    assert_eq!(key("1", Some("q4")).unwrap().as_str(), "1@q4");
    // The old sanitiser mapped all of these to the same directory.
    let inputs = [
        "a/b", "a_b", "a b", "a:b", "A", "a", "a@b", "1.0", "1_0", "..", "é",
    ];
    let keys: Vec<String> = inputs
        .iter()
        .map(|r| key(r, None).unwrap().as_str().to_string())
        .collect();
    let unique: std::collections::BTreeSet<_> = keys.iter().collect();
    assert_eq!(unique.len(), inputs.len(), "collision among {keys:?}");
    assert_ne!(key("a", Some("b")).unwrap(), key("a@b", None).unwrap());
    assert!(key("", None).is_err());
    for k in &keys {
        assert!(RevisionKey::parse(k).is_ok(), "encoded key {k} must parse");
        assert!(!k.contains('/') && !k.contains("..") && !k.starts_with('.'));
    }
}

#[cfg(unix)]
#[test]
fn uninstall_never_follows_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("models");
    std::fs::create_dir_all(&root).unwrap();
    let victim = tmp.path().join("victim");
    std::fs::create_dir_all(victim.join("revisions/1@q4")).unwrap();
    std::fs::write(victim.join("precious.txt"), b"keep").unwrap();
    std::fs::write(victim.join("revisions/1@q4/f"), b"keep").unwrap();
    let store = local(Store::new(&root, "test-app"));

    // <root>/demo -> victim: uninstall removes the link only.
    std::os::unix::fs::symlink(&victim, root.join("demo")).unwrap();
    store.uninstall("demo").unwrap();
    assert!(!root.join("demo").exists() && std::fs::symlink_metadata(root.join("demo")).is_err());
    assert_eq!(std::fs::read(victim.join("precious.txt")).unwrap(), b"keep");

    // <root>/demo/revisions -> victim/revisions: mutations refuse to run through it.
    std::fs::create_dir_all(root.join("demo")).unwrap();
    std::os::unix::fs::symlink(victim.join("revisions"), root.join("demo/revisions")).unwrap();
    std::fs::write(
        root.join("demo/state.json"),
        br#"{"id":"demo","active":null,"history":[],"revisions":{"1@q4":{"revision":"1","quant":"q4","installed_at_unix":0,"files":[{"path":"f","bytes":4,"sha256":"x"}]}}}"#,
    )
    .unwrap();
    assert!(store.uninstall_revision("demo", "1@q4").is_err());
    assert!(store.rollback("demo", Some("1@q4")).is_err());
    assert_eq!(
        std::fs::read(victim.join("revisions/1@q4/f")).unwrap(),
        b"keep"
    );
    assert!(store.active_dir("demo").is_none());
}

/// Same-key repair where the repaired payload differs in size from the
/// ledger. Kill the process after each durable step of the swap; the next
/// lock holder must leave the model either fully old or fully new, never missing.
#[test]
fn repair_swap_survives_a_kill_at_every_durable_step() {
    for point in [
        CrashPoint::AfterAside,
        CrashPoint::AfterSwap,
        CrashPoint::AfterState,
    ] {
        let fx = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let store = local(Store::new(tmp.path(), "test-app"));
        let out = store.install(&fx.spec, &opts("2"), |_| {}).unwrap();
        let model = out.dir.join("model.bin");
        assert_eq!(std::fs::read(&model).unwrap(), fx.v2);

        // Corrupt one byte (size unchanged), and re-pin the manifest to v1's payload.
        let mut bad = fx.v2.clone();
        bad[10] ^= 0xff;
        std::fs::write(&model, &bad).unwrap();
        let mut spec = fx.spec.clone();
        spec.revisions[1].files[0] = {
            let mut f = spec.revisions[0].files[0].clone();
            f.path = "model.bin".into();
            f
        };

        let mut o = opts("2");
        o.crash_after = Some(point);
        let err = store.install(&spec, &o, |_| {}).unwrap_err();
        assert!(err.message.contains("injected crash"), "{err}");

        // "Restart": the next operation recovers before anything else.
        let restored = store.recover("demo").unwrap();
        let dir = store.revision_dir("demo", "2@q4").unwrap();
        assert!(
            dir.is_dir(),
            "{point:?}: revision directory must exist after recovery"
        );
        assert!(
            !tmp.path().join(".demo.previous-aside").exists(),
            "{point:?}: aside cleaned up"
        );
        let body = std::fs::read(dir.join("model.bin")).unwrap();
        match point {
            CrashPoint::AfterAside => {
                assert!(restored, "{point:?}: previous revision restored");
                assert_eq!(
                    body, bad,
                    "{point:?}: ledger-consistent previous content back in place"
                );
                assert!(store.active_dir("demo").is_some());
            }
            // The replacement brings its own manifest, so once swapped in it is complete.
            CrashPoint::AfterSwap | CrashPoint::AfterState => {
                assert!(!restored);
                assert_eq!(body, fx.v1, "{point:?}: committed replacement kept");
                assert!(store.verify("demo", "2@q4", VerifyMode::Full));
            }
        }
        // Retrying always converges on the new payload.
        store.install(&spec, &opts("2"), |_| {}).unwrap();
        assert_eq!(std::fs::read(dir.join("model.bin")).unwrap(), fx.v1);
        assert!(store.verify("demo", "2@q4", VerifyMode::Full));
    }
}

/// An app may keep its own files in a model's folder. Killed after the new entry is in place but
/// before they are moved over, the upgrade must not lose them.
#[test]
fn a_kill_in_an_upgrade_keeps_the_apps_own_files() {
    for point in [CrashPoint::AfterSwap, CrashPoint::AfterState] {
        let fx = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let store = local(Store::new(tmp.path(), "test-app"));
        let dir = store.install(&fx.spec, &opts("1"), |_| {}).unwrap().dir;
        std::fs::write(dir.join("notes.txt"), b"mine").unwrap();
        std::fs::create_dir(dir.join("own")).unwrap();
        std::fs::write(dir.join("own/settings"), b"mine too").unwrap();

        let mut o = opts("2");
        o.crash_after = Some(point);
        let err = store.install(&fx.spec, &o, |_| {}).unwrap_err();
        assert!(err.message.contains("injected crash"), "{err}");
        assert!(!dir.join("notes.txt").exists(), "{point:?}: not moved yet");

        store.recover("demo").unwrap();
        assert_eq!(std::fs::read(dir.join("notes.txt")).unwrap(), b"mine");
        assert_eq!(
            std::fs::read(dir.join("own/settings")).unwrap(),
            b"mine too"
        );
        assert_eq!(std::fs::read(dir.join("model.bin")).unwrap(), fx.v2);
        assert!(store.verify("demo", "2@q4", VerifyMode::Full), "{point:?}");
        assert!(!tmp.path().join(".demo.previous-aside").exists());
    }
}

/// When the app's files cannot be moved over, the replaced entry stays with them inside, through
/// every later recovery, and the error says where.
#[cfg(unix)]
#[test]
fn files_that_cannot_be_moved_over_stay_in_the_replaced_entry() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path, mode| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    let fx = fixture();
    let tmp = tempfile::tempdir().unwrap();
    let store = local(Store::new(tmp.path(), "test-app"));
    let dir = store.install(&fx.spec, &opts("1"), |_| {}).unwrap().dir;
    std::fs::create_dir(dir.join("own")).unwrap();
    std::fs::write(dir.join("own/settings"), b"mine").unwrap();
    // A folder that is not writable cannot move to another parent.
    mode(&dir.join("own"), 0o555);

    let aside = tmp.path().join(".demo.previous-aside");
    let install = store.install(&fx.spec, &opts("2"), |_| {}).unwrap_err();
    let recover = store.recover("demo").unwrap_err();
    for err in [install, recover] {
        assert!(
            err.message.contains(&aside.display().to_string()),
            "the error names the folder: {err}"
        );
    }
    assert_eq!(std::fs::read(aside.join("own/settings")).unwrap(), b"mine");
    let active = store.active_dir("demo").expect("the new revision loads");
    assert_eq!(std::fs::read(active.join("model.bin")).unwrap(), fx.v2);

    mode(&aside.join("own"), 0o755);
    store.recover("demo").unwrap();
    assert_eq!(std::fs::read(dir.join("own/settings")).unwrap(), b"mine");
    assert!(!aside.exists());
}

/// A model folder with `files` and a manifest that lists `listed` of them.
fn entry(dir: &std::path::Path, files: &[(&str, &str)], listed: &[&str]) {
    for (path, body) in files {
        let at = dir.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, body).unwrap();
    }
    let listed: Vec<_> = listed
        .iter()
        .map(|path| serde_json::json!({ "path": path }))
        .collect();
    let manifest = serde_json::json!({"id": "demo", "version": "1", "files": listed});
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
}

#[test]
fn recovery_moves_the_apps_files_over_and_drops_the_old_model() {
    use rightkit_models::suite::archive::{cleanup_staging_dirs, recover_orphaned_install};
    let tmp = tempfile::tempdir().unwrap();
    let (aside, dest) = (
        tmp.path().join(".demo.previous-aside"),
        tmp.path().join("demo"),
    );
    entry(
        &aside,
        &[
            ("model.bin", "old"),
            ("onnx/part.bin", "old"),
            ("onnx/notes.txt", "mine"),
            ("both.txt", "mine"),
            ("same.txt", "same"),
        ],
        &["model.bin", "onnx/part.bin"],
    );
    entry(
        &dest,
        &[
            ("model.bin", "new"),
            ("both.txt", "new"),
            ("same.txt", "same"),
        ],
        &["model.bin", "both.txt", "same.txt"],
    );
    let stale = tmp.path().join(".demo.installing-1-1");
    std::fs::create_dir(&stale).unwrap();

    // The clean-up of dead installs leaves the replaced entry to the recovery.
    cleanup_staging_dirs(tmp.path());
    assert!(!stale.exists());
    assert!(aside.join("onnx/notes.txt").is_file());

    assert!(!recover_orphaned_install(tmp.path(), "demo").unwrap());
    let read = |path: &str| std::fs::read_to_string(dest.join(path)).ok();
    assert_eq!(read("model.bin").as_deref(), Some("new"));
    assert_eq!(read("onnx/part.bin"), None, "a file of the old model");
    assert_eq!(read("onnx/notes.txt").as_deref(), Some("mine"));
    assert_eq!(read("both.txt").as_deref(), Some("new"), "the newer wins");
    assert_eq!(read("both.txt.previous").as_deref(), Some("mine"));
    assert_eq!(read("same.txt.previous"), None, "no copy of equal bytes");
    assert!(!aside.exists());
}

/// What an app may keep is not limited to plain new names: a folder the new model has a file
/// for, a link, and a file called like one of the old layout's.
#[cfg(unix)]
#[test]
fn recovery_moves_over_whatever_the_app_kept() {
    use rightkit_models::suite::archive::recover_orphaned_install;
    let tmp = tempfile::tempdir().unwrap();
    let (aside, dest) = (
        tmp.path().join(".demo.previous-aside"),
        tmp.path().join("demo"),
    );
    entry(
        &aside,
        &[
            ("onnx/part.bin", "old"),
            ("onnx/notes.txt", "mine"),
            ("state.json", "mine"),
        ],
        &["onnx/part.bin"],
    );
    std::os::unix::fs::symlink("state.json", aside.join("link")).unwrap();
    entry(&dest, &[("onnx", "new")], &["onnx"]);

    recover_orphaned_install(tmp.path(), "demo").unwrap();
    let read = |path: &str| std::fs::read_to_string(dest.join(path)).ok();
    assert_eq!(read("onnx").as_deref(), Some("new"));
    assert_eq!(read("onnx.previous/notes.txt").as_deref(), Some("mine"));
    assert_eq!(read("onnx.previous/part.bin"), None);
    assert_eq!(read("state.json").as_deref(), Some("mine"));
    assert_eq!(read("link").as_deref(), Some("mine"));
    assert!(!aside.exists());
}

/// An entry may be a link to a folder elsewhere. Replacing it takes the link away and leaves that
/// folder alone.
#[cfg(unix)]
#[test]
fn replacing_a_linked_entry_leaves_the_linked_folder_alone() {
    use rightkit_models::suite::archive::recover_orphaned_install;
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    entry(
        &elsewhere,
        &[("model.bin", "old"), ("notes.txt", "mine")],
        &["model.bin"],
    );
    let root = tmp.path().join("models");
    let aside = root.join(".demo.previous-aside");
    entry(&root.join("demo"), &[("model.bin", "new")], &["model.bin"]);
    std::os::unix::fs::symlink(&elsewhere, &aside).unwrap();

    recover_orphaned_install(&root, "demo").unwrap();
    assert!(std::fs::symlink_metadata(&aside).is_err(), "link is gone");
    assert!(elsewhere.join("model.bin").is_file());
    assert!(elsewhere.join("notes.txt").is_file());
    assert!(!root.join("demo/notes.txt").exists());
}

/// Killed right after an archive landed in place of an entry without a manifest, the recovery
/// knows the model's files from the list the install left in the replaced entry.
#[test]
fn an_entry_without_a_manifest_is_judged_by_the_list_the_install_left() {
    use rightkit_models::suite::archive::recover_orphaned_install;
    let tmp = tempfile::tempdir().unwrap();
    let (aside, dest) = (
        tmp.path().join(".demo.previous-aside"),
        tmp.path().join("demo"),
    );
    entry(
        &aside,
        &[("old.bin", "old"), ("notes.txt", "mine")],
        &["old.bin"],
    );
    std::fs::rename(
        aside.join("manifest.json"),
        aside.join(".replaced-files.json"),
    )
    .unwrap();
    std::fs::create_dir(&dest).unwrap();
    std::fs::write(dest.join("model.bin"), "new").unwrap();

    recover_orphaned_install(tmp.path(), "demo").unwrap();
    assert!(dest.join("notes.txt").is_file());
    assert!(!dest.join("old.bin").exists());
    assert!(!dest.join(".replaced-files.json").exists());
    assert!(!aside.exists());
}

/// Whose files are whose is never guessed from a manifest that is there but cannot be read.
#[cfg(unix)]
#[test]
fn an_unreadable_manifest_stops_the_recovery_and_loses_nothing() {
    use rightkit_models::suite::archive::recover_orphaned_install;
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let (aside, dest) = (
        tmp.path().join(".demo.previous-aside"),
        tmp.path().join("demo"),
    );
    entry(
        &aside,
        &[("model.bin", "old"), ("notes.txt", "mine")],
        &["model.bin"],
    );
    entry(&dest, &[("other.bin", "new")], &["other.bin"]);
    let manifest = aside.join("manifest.json");
    let mode =
        |mode| std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    let err = recover_orphaned_install(tmp.path(), "demo").unwrap_err();
    assert!(err.contains(&aside.display().to_string()), "{err}");
    assert!(aside.join("notes.txt").is_file());

    mode(0o644);
    recover_orphaned_install(tmp.path(), "demo").unwrap();
    assert!(dest.join("notes.txt").is_file());
    assert!(!dest.join("model.bin").exists(), "a file of the old model");
}

/// Deleting the replaced entry can be cut short too. What is left must still say which files were
/// the model's, or the next recovery would take them for the app's.
#[cfg(unix)]
#[test]
fn a_half_deleted_replaced_entry_still_knows_the_models_files() {
    use rightkit_models::suite::archive::recover_orphaned_install;
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let (aside, dest) = (
        tmp.path().join(".demo.previous-aside"),
        tmp.path().join("demo"),
    );
    entry(&aside, &[("onnx/part.bin", "old")], &["onnx/part.bin"]);
    entry(&dest, &[("model.bin", "new")], &["model.bin"]);
    let locked = aside.join("onnx");
    let mode =
        |mode| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    recover_orphaned_install(tmp.path(), "demo").unwrap();
    assert!(locked.join("part.bin").is_file(), "could not be deleted");
    assert!(aside.join("manifest.json").is_file(), "goes last");

    mode(0o755);
    recover_orphaned_install(tmp.path(), "demo").unwrap();
    assert!(!aside.exists());
    assert!(!dest.join("onnx").exists(), "nothing of the old model");
}

/// An archive install over an entry an earlier kill left aside: the app's file in it goes along.
#[test]
fn an_archive_install_settles_an_older_aside_first() {
    use rightkit_models::suite::archive::install_tar_gz;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("models");
    let (aside, dest) = (root.join(".demo.previous-aside"), root.join("demo"));
    entry(
        &aside,
        &[("model.bin", "old"), ("notes.txt", "mine")],
        &["model.bin"],
    );
    entry(&dest, &[("model.bin", "newer")], &["model.bin"]);
    let archive = tmp.path().join("pkg.tgz");
    std::fs::write(&archive, tar_gz("pkg", "model.bin", b"newest")).unwrap();

    install_tar_gz(&archive, &root, "demo").unwrap();
    assert_eq!(std::fs::read(dest.join("model.bin")).unwrap(), b"newest");
    assert_eq!(std::fs::read(dest.join("notes.txt")).unwrap(), b"mine");
    assert!(!dest.join("model.bin.previous").exists());
    assert!(!aside.exists());
}

/// Test stores may reach the local mock server on 127.0.0.1 and nothing else.
fn local(store: Store) -> Store {
    store
        .with_http_options(rightkit_models::http::ModelHttpOptions {
            proxy: rightkit_models::http::ProxyMode::None,
            ..Default::default()
        })
        .with_address_policy(
            rightkit_http::AddressPolicy::public_web()
                .allow_if(vec!["127.0.0.1".to_string()], |ip| ip.is_loopback()),
        )
}

#[test]
fn fit_is_measured_only_with_evidence_for_the_profile() {
    let hw = Hardware {
        os: "macos".into(),
        arch: "aarch64".into(),
        memory_gb: Some(24.0),
        gpus: vec![Gpu {
            name: "Apple GPU".into(),
            vram_gb: None,
            unified: true,
            backends: vec!["metal".into()],
            vram_mib: None,
            source: None,
        }],
        profile: String::new(),
        source: "override".into(),
        profile_aliases: vec![],
    };
    let hw = Hardware {
        profile: hw.profile_id(),
        ..hw
    };
    assert_eq!(hw.profile, "macos-24gb-unified");
    let small = Requirements {
        unified_memory_gb: Some(8.0),
        ..Default::default()
    };
    let huge = Requirements {
        unified_memory_gb: Some(40.0),
        ..Default::default()
    };
    let m: Measurement =
        serde_json::from_str(r#"{"profile":"macos-24gb","peak_rss_gb":2.3}"#).unwrap();

    assert_eq!(hw.estimate_fit(&small, &[]).kind, FitKind::Estimated);
    let measured = hw.estimate_fit(&small, std::slice::from_ref(&m));
    assert_eq!(
        measured.kind,
        FitKind::Measured,
        "recorded macos-24gb applies to macos-24gb-unified"
    );
    assert_eq!(measured.evidence.unwrap().extra["peak_rss_gb"], 2.3);
    assert_eq!(hw.estimate_fit(&huge, &[]).kind, FitKind::Unsupported);
    assert_eq!(
        hw.estimate_fit(&Requirements::default(), &[]).kind,
        FitKind::Unqualified
    );
    assert!(
        Hardware::probe().memory_gb.is_some_and(|g| g > 0.0),
        "real probe returns RAM"
    );
}
