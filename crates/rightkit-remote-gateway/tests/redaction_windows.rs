//! A secret stays masked whatever part of a file a caller asks for. Real files in a temporary
//! folder, read through the same functions the tools call.

use rightkit_remote_gateway::redact::{self, CONTEXT};
use rightkit_remote_gateway::settings::Settings;
use rightkit_remote_gateway::{Origin, confine, files, files_write};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "rightkit-redaction-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("temporary folder");
        Folder(path)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(&path, bytes).expect("temporary file");
        path.to_str().expect("path").to_string()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn approve(folder: &Path) -> Settings {
    Settings {
        enabled: true,
        roots: vec![folder.to_str().expect("path").to_string()],
        ..Settings::default()
    }
}

fn token() -> String {
    format!("gh{}{}", "p_", "Zq7".repeat(12))
}

/// A key block as OpenSSL writes it, with `lines` lines of 64 characters.
fn pem(lines: usize) -> String {
    let dashes = "-----";
    let body = format!("{}\n", "MIIEvQIBADANBgkq".repeat(4)).repeat(lines);
    format!("{dashes}BEGIN PRIVATE KEY{dashes}\n{body}{dashes}END PRIVATE KEY{dashes}\n")
}

/// What a read returned, decoded, as text.
fn returned(answer: &Value) -> String {
    let content = answer["content"].as_str().expect("content");
    if answer["encoding"] == "utf-8" {
        return content.to_string();
    }
    let value = |b: u8| -> u32 {
        let found = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        u32::from(found)
    };
    let digits: Vec<u32> = content.bytes().filter(|b| *b != b'=').map(value).collect();
    let bytes: Vec<u8> = digits
        .chunks(4)
        .flat_map(|part| {
            let joined = part.iter().fold(0u32, |all, d| (all << 6) | d) << (6 * (4 - part.len()));
            joined.to_be_bytes()[1..part.len()].to_vec()
        })
        .filter(|b| *b != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn no_byte_window_returns_a_piece_of_a_key() {
    let folder = Folder::new();
    let key = token();
    let text = format!("name = one\nkey = {key}\nlast = two\n");
    let path = folder.file("notes.txt", text.as_bytes());
    let settings = approve(&folder.0);
    for offset in 0..text.len() as u64 {
        for limit in [1, 3, 8, 20, 200] {
            let answer = files::read(&settings, &path, Some(offset), Some(limit), true)
                .expect("a window of the file");
            let shown = returned(&answer);
            assert!(
                !shown.contains("Zq"),
                "offset {offset}, limit {limit}: {shown}"
            );
            assert!(
                !shown.contains("q7"),
                "offset {offset}, limit {limit}: {shown}"
            );
        }
    }
    let whole = files::read(&settings, &path, None, None, true).expect("the file");
    assert_eq!(
        whole["content"],
        "name = one\nkey = [redacted]\nlast = two\n"
    );
    let end = files::read(&settings, &path, Some(text.len() as u64 + 9), None, true)
        .expect("past the end");
    assert_eq!((&end["content"], &end["bytes"]), (&json!(""), &json!(0)));
}

#[test]
fn a_key_block_stays_masked_from_its_middle() {
    let folder = Folder::new();
    let block = pem(48);
    let text = format!("{}\n{block}after\n", "x".repeat(CONTEXT * 2));
    let path = folder.file("deploy_key", text.as_bytes());
    let settings = approve(&folder.0);
    let start = (text.len() - block.len()) as u64;
    for offset in [start, start + 40, start + 1000, start + 3000] {
        let answer = files::read(&settings, &path, Some(offset), Some(200), true).expect("window");
        assert!(!returned(&answer).contains("MIIE"), "offset {offset}");
    }
    let lines = files::read_more(
        &settings,
        Some(&path),
        &json!({"startLine": 10, "endLine": 52}),
        None,
        None,
        true,
    )
    .expect("lines");
    let shown = lines["content"].as_str().expect("content");
    assert!(!shown.contains("MIIE"), "{shown}");
    assert!(shown.ends_with("after\n"), "{shown}");
    let tail = files::info(&settings, &path, &json!({"tail": 5}), true).expect("tail");
    let shown = tail["tail"]["text"].as_str().expect("text");
    assert_eq!(shown, "[redacted]\nafter");
}

#[test]
fn text_that_is_not_utf_8_is_masked_too() {
    let folder = Folder::new();
    let settings = approve(&folder.0);
    let key = token();
    let mut latin = format!("caf\u{e9} {key} end").into_bytes();
    let bad = latin.iter().position(|b| *b == 0xc3).expect("e acute");
    latin.remove(bad);
    let path = folder.file("latin.txt", &latin);
    let answer = files::read(&settings, &path, None, None, true).expect("latin");
    assert_eq!(
        (&answer["encoding"], &answer["redactions"]),
        (&json!("base64"), &json!(1))
    );
    let shown = returned(&answer);
    assert!(!shown.contains("Zq7") && shown.contains("end"), "{shown}");

    let utf16: Vec<u8> = format!("a {key} b")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let path = folder.file("wide.txt", &utf16);
    for offset in [0, 4, 9, 20] {
        let answer = files::read(&settings, &path, Some(offset), None, true).expect("wide");
        assert!(!returned(&answer).contains("Zq"), "offset {offset}");
    }
    // Without a secret the bytes come back as they are.
    let path = folder.file("plain.bin", &[0xff, 0xfe, 0x01]);
    let answer = files::read(&settings, &path, None, None, true).expect("binary");
    assert_eq!(
        (&answer["content"], &answer["redactions"]),
        (&json!("//4B"), &json!(0))
    );
}

#[test]
fn a_content_search_does_not_confirm_a_guess() {
    let folder = Folder::new();
    let settings = approve(&folder.0);
    let key = token();
    folder.file(
        "notes.txt",
        format!("alpha {key} omega\n{}", pem(4)).as_bytes(),
    );
    let found = |query: &str| {
        files::find(
            &settings,
            query,
            None,
            &[],
            None,
            &json!({"mode": "content"}),
            true,
        )
        .expect("search")
    };
    assert_eq!(found(&key[..8])["returned"], 0);
    assert_eq!(found("MIIEvQ")["returned"], 0);
    // Nor does the mask's own word: "redact" stands in the shown line only.
    folder.file("other.txt", b"password=Xredact9 rest\n");
    assert_eq!(found("redact")["returned"], 0);
    let hit = found("omega");
    assert_eq!(
        hit["results"][0]["matches"][0]["text"],
        "alpha [redacted] omega"
    );
}

#[test]
fn an_approved_config_folder_keeps_its_credential_parts_closed() {
    let folder = Folder::new();
    let settings = approve(&folder.0.join(".config"));
    let open = folder.file(".config/app/settings.toml", b"a = 1\n");
    let closed = folder.file(".config/gh/hosts.yml", b"b = 2\n");
    assert!(files::read(&settings, &open, None, None, true).is_ok());
    let refused = files::read(&settings, &closed, None, None, true).expect_err("credentials");
    assert_eq!(refused.code, "sensitive_path");
    let named = files::find(&settings, "hosts", None, &[], None, &json!({}), true).expect("search");
    assert_eq!(named["returned"], 0);

    let settings = approve(&folder.0.join(".cargo"));
    let closed = folder.file(".cargo/credentials.toml", b"c = 3\n");
    let roots = confine::approved_roots(&settings).expect("folder");
    let refused = confine::resolve(&roots, &closed).expect_err("credentials");
    assert_eq!(refused.code, "sensitive_path");
}

#[test]
fn a_block_cut_at_its_start_is_masked_up_to_its_end() {
    // A word that touches the key lines goes with them: too much is masked rather than too little.
    let block = pem(3);
    let cut = &block[block.len() - 160..];
    let (clean, count) = redact::redact(&format!("a line of prose\n{cut}next"));
    assert_eq!((clean.as_str(), count), ("a line of [redacted]\nnext", 1));
    let report = "done\n-----END OF REPORT-----\n";
    assert_eq!(redact::redact(report), (report.to_string(), 0));
}

#[test]
fn many_markers_on_one_line_are_looked_at_once() {
    let line = "-----END ".repeat(200_000);
    let started = std::time::Instant::now();
    let _ = redact::redact(&line);
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn a_key_after_a_colour_code_is_masked() {
    let key = token();
    for before in [
        "\u{1b}[32m",
        "[1;32m",
        "32m",
        "\u{1b}[1;38;2;255;255;255m",
        "\u{1b}[01;31m\u{1b}[K",
        "\u{1b}(B",
    ] {
        let (clean, count) = redact::redact(&format!("{before}{key} end"));
        assert_eq!((clean, count), (format!("{before}[redacted] end"), 1));
    }
}

#[test]
fn an_edit_does_not_confirm_a_guess() {
    let folder = Folder::new();
    let mut settings = approve(&folder.0);
    settings.files_write = true;
    let key = token();
    let path = folder.file("notes.txt", format!("name = one\nkey = {key}\n").as_bytes());
    let refused = |edits: Value| {
        let args = json!({"path": path, "edits": edits});
        files_write::patch(&settings, Origin::Gateway, &args).expect_err("a guess")
    };
    let guess = &key[..8];
    let right = refused(json!([{"old": guess, "new": "x"}]));
    assert_eq!(right.code, "edit_not_found");
    // An earlier edit in the same call does not uncover the key for a later one.
    let after = refused(json!([{"old": "key = ", "new": "k"}, {"old": guess, "new": "x"}]));
    assert_eq!(after.code, "edit_not_found");
    assert!(
        !after.to_json().to_string().contains("Zq7"),
        "the hint shows no key"
    );
}
