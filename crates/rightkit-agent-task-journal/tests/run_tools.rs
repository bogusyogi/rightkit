use std::path::{Path, PathBuf};

use rightkit_agent_task_journal::{claude_cli, receipts, tool_result};
use serde_json::json;

const CONFIG: &str = "/run/mcp.json";

fn args<'a>(list: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut all = vec![
        "--tools",
        "",
        "--strict-mcp-config",
        "--mcp-config",
        CONFIG,
        "--allowedTools",
        list,
    ];
    all.extend_from_slice(extra);
    all
}

#[test]
fn only_the_one_servers_tools_pass() {
    let ok = |all: &[&str]| claude_cli::only_server_tools_args(all, Path::new(CONFIG), "host");
    assert!(ok(&args("mcp__host__a,mcp__host__b", &[])));
    for list in [
        "",
        "Bash",
        "mcp__host__*",
        "mcp__other__a",
        "mcp__host__a,Bash",
    ] {
        assert!(!ok(&args(list, &[])), "{list}");
    }
    for extra in [
        &["--dangerously-skip-permissions"][..],
        &["--permission-mode", "auto"],
        &["--add-dir", "/"],
        &["--allow-dangerously-skip-permissions"],
        &["--disallowedTools", "Bash"],
        &["--mcp-config", CONFIG],
        &["--allowed-tools", "mcp__host__a"],
        &["--tools", "Bash"],
    ] {
        assert!(!ok(&args("mcp__host__a", extra)), "{extra:?}");
    }
    assert!(!claude_cli::only_server_tools_args(
        &args("mcp__host__a", &[]),
        Path::new("/elsewhere.json"),
        "host"
    ));
}

#[test]
fn only_the_deny_all_pairs_are_stripped() {
    let mut list: Vec<String> = [
        "--disallowedTools",
        "*",
        "-p",
        "--disallowedTools",
        "Bash",
        "--disallowedTools",
        "*",
    ]
    .map(String::from)
    .to_vec();
    claude_cli::strip_disallow_all(&mut list);
    assert_eq!(list, ["-p", "--disallowedTools", "Bash"]);
}

#[test]
fn a_picture_leaves_the_text_and_a_large_one_is_dropped() {
    let mut value = json!({"screenshot": {"base64": "abcd", "mime": "image/jpeg"}});
    assert_eq!(
        tool_result::split_image(&mut value, 4),
        Some(("image/jpeg".into(), "abcd".into()))
    );
    assert!(value["screenshot"].get("base64").is_none());
    let mut large = json!({"encoding": "base64", "mime": "image/png", "content": "abcde"});
    assert_eq!(tool_result::split_image(&mut large, 4), None);
    assert!(large.get("content").is_none());
    let mut other = json!({"encoding": "base64", "mime": "text/plain", "content": "abcd"});
    assert_eq!(tool_result::split_image(&mut other, 4), None);
    assert_eq!(other["content"], "abcd");
}

#[test]
fn long_text_is_cut_at_a_character() {
    assert_eq!(tool_result::cap_text("short".into(), 2048), "short");
    let cut = tool_result::cap_text("é".repeat(1025), 2047);
    assert!(cut.starts_with(&"é".repeat(1023)));
    assert!(!cut.starts_with(&"é".repeat(1024)));
    assert!(cut.ends_with(" ...[cut: the result was longer than 1 KiB]"));
}

struct Audit(PathBuf);

impl Audit {
    fn new(name: &str, text: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rightkit-receipts-{}-{name}.jsonl",
            std::process::id()
        ));
        std::fs::write(&path, text).expect("write");
        Audit(path)
    }
}

impl Drop for Audit {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0) {
            eprintln!("{}: {error}", self.0.display());
        }
    }
}

#[test]
fn an_effect_with_no_clean_end_is_not_shown_harmless() {
    let begin = r#"{"task":"t","seq":1,"phase":"begin","tool":"a.b","effect":true}"#;
    let refused = r#"{"task":"t","seq":1,"phase":"end","tool":"a.b","effect":true,"code":"no"}"#;
    let ran = r#"{"task":"t","seq":1,"phase":"end","tool":"a.b","effect":true,"code":"ok"}"#;
    let check = |name: &str, text: String| {
        let audit = Audit::new(name, &text);
        receipts::shows_no_effect(&[Path::new("/absent"), &audit.0], "t", &["no"])
    };
    assert!(check("none", String::new()));
    assert!(check("refused", format!("{begin}\n{refused}\n")));
    assert!(!check("ran", format!("{begin}\n{ran}\n")));
    assert!(!check("unfinished", format!("{begin}\n")));
    assert!(!check("torn", format!("{begin}\n{refused}\n{{\"task\":")));
    let audit = Audit::new("calls", &format!("{begin}\n{ran}\n"));
    assert_eq!(
        receipts::finished_calls(&[&audit.0], "t"),
        [json!({"tool": "a.b", "outcome": "ok"})]
    );
}
