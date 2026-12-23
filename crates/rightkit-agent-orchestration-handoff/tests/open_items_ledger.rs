//! The open-items ledger end to end (rightkit#1495): `bootstrap` over a real transcript and git
//! workspace, `continuity`, then `validate-handoff` over the written packet. An empty ledger with
//! no reason is refused, and removing one ledger row or one procedure step fails validation.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_agent_orchestration_handoff::l1_port::{self, RunEnv};
use rightkit_agent_orchestration_handoff::l1b_port;
use serde_json::{json, Value};

const SESSION: &str = "s-ledger";
const ITEMS: [&str; 3] = ["rel-publish", "rel-install", "rel-notify"];
const STEPS: [&str; 6] = [
    "bump the package versions",
    "publish the packages",
    "install on both hosts",
    "verify the installed signatures",
    "push the release commit",
    "notify the consumer project",
];

/// Scratch space outside temp, cache and scratch folders, which the validator refuses as packet
/// storage.
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let name = format!("rk-handoff-ledger-{}", std::process::id());
        let refused = [
            "temp",
            "tmp",
            ".tmp",
            "temporary",
            "cache",
            ".cache",
            "scratch",
        ];
        let base = [
            Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target")),
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        .find(|path| {
            path.components().all(|part| {
                !refused.contains(&part.as_os_str().to_string_lossy().to_lowercase().as_str())
            })
        })
        .expect("a durable folder for the fixture");
        let dir = base.join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("fixture dir");
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=rk", "-c", "user.email=rk@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn handoff(env: &RunEnv, argv: &[&str]) -> (i32, String) {
    let argv: Vec<String> = argv.iter().map(|arg| arg.to_string()).collect();
    let mut out = Vec::new();
    let code = l1_port::run(&argv, env, &mut out);
    (code, String::from_utf8(out).expect("utf-8 output"))
}

fn source_block(open_items: Value, none_reason: Option<&str>) -> Value {
    let mut block = json!({
        "schema": "legion.handoff.source-block.v1",
        "memory": {"absent_reason": "this source keeps no memory folder"},
        "open_items": open_items,
        "procedures": [{"name": "release", "steps": STEPS, "steps_source": "docs/release.md"}],
    });
    if let Some(reason) = none_reason {
        block["open_items_none_reason"] = json!(reason);
    }
    block
}

fn packet(workspace: &str, out: &Path, context: &Value, block_sha: &str) -> String {
    let packet = text(&out.join("handoff.md"));
    let receipt = text(&out.join("handoff.receipt.json"));
    let context_path = text(&out.join("context.json"));
    let source = context["source"]["sha256"].as_str().expect("source sha");
    let source = source.trim_start_matches("sha256:");
    let cutoff = context["source"]["cutoffBytes"].as_u64().expect("cutoff");
    let labels = |pairs: &[(&str, &str)]| -> String {
        pairs
            .iter()
            .map(|(label, value)| format!("- **{label}:** {value}\n"))
            .collect()
    };
    let command = |label: &str, flag: &str| {
        format!(
            "- **{label}:**\n\n```sh\nrightkit script handoff/validate-handoff \"{packet}\" {flag} \"{receipt}\" --context \"{context_path}\"\n```\n\n"
        )
    };
    let mut doc = String::from("# COLD-START HANDOFF: package release\n\n## 0. Handoff Control\n");
    doc += &labels(&[
        ("Handoff ID", "handoff-ledger-0001"),
        ("Created", "2026-01-05T10:00:00Z"),
        ("Source task / chat", "release run of the packages"),
        ("Target", "a new release chat"),
        ("Author", "the source release chat"),
        ("Receiver role", "release operator"),
        ("Proceed mode", "READBACK_ONLY"),
        ("Readiness", "READY"),
        ("Handoff reason", "the source context is full"),
        ("Source evidence mode", "TRANSCRIPT_INGEST"),
        ("Transcript evidence path", &context_path),
        (
            "Source prefix receipt",
            &format!("PLATFORM:claude SESSION_ID:{SESSION} CUTOFF_BYTES:{cutoff} SHA256:{source} PARSER_VERSION:native-1"),
        ),
        ("Packet path", &packet),
        ("Receipt path", &receipt),
        (
            "Source assertion (hash-bound claim, not transcript evidence)",
            block_sha,
        ),
        ("Source memory", "ABSENT: this source keeps no memory folder"),
        ("Identifier accounting window", "last 5 turns"),
    ]);
    doc += "\n## 1. Intent & Mission\n";
    doc += &labels(&[
        (
            "Original user intent verbatim",
            "Release it and install on both hosts.",
        ),
        ("Underlying goal", "every host runs the new release"),
        ("Current objective", "finish the release procedure"),
        ("Definition of success", "all six release steps have output"),
        ("Out of scope", "changes to package behaviour"),
        ("First responsibility", "read back the open items"),
        ("Must not do first", "publish before the readback"),
    ]);
    doc += "\n## 2. Current State\n";
    doc += &labels(&[
        ("Phase", "release preparation"),
        ("Completed", "the source changes are committed"),
        ("In progress", "version bump of the packages"),
        ("Blocked", "nothing is blocked today"),
        ("Not started", "publish, install and notify"),
        ("Last action", "wrote this handoff packet"),
        ("Last observed result", "the workspace is clean"),
        ("Active goal / plan", "follow docs/release.md"),
        ("Current hypothesis", "the release will pass as before"),
        ("Work type", "OPERATIONS"),
    ]);
    doc += "\n## 3. Environment & Active Work\n";
    doc += &labels(&[
        ("Workspace / repo", workspace),
        ("Branch / version", "main at the seed commit"),
        ("Baseline revision", "the seed commit of main"),
        ("Dirty state", "clean work tree"),
        ("OS / shell", "the host default shell"),
        ("Tools / dependencies", "git and the package tools"),
        ("Services / processes", "no service is running"),
        ("Agents / tasks / threads", "no agent is running"),
        ("Scheduled work", "nothing is scheduled"),
        ("Credentials / access", "registry login already on the host"),
    ]);
    doc += "\n## 4. Decisions, Invariants & User Corrections\n\
| Decision | Value | Source | State | Consequence |\n|---|---|---|---|---|\n\
| release order | publish before install | release runbook | LOCKED | installs use published packages |\n\n\
## 5. Artifacts & Evidence\n\
| Artifact | Path | Owner | State | Evidence | Refresh |\n|---|---|---|---|---|---|\n\
| release runbook | docs/release.md | source chat | committed | seed commit of main | read it again |\n\n\
## 6. Failures, Dead Ends & Attempts\n\
| Attempt | Action | Result | Cause | Evidence | Status | Next move |\n|---|---|---|---|---|---|---|\n\
| earlier release | stopped at publish | hosts not installed | steps left out | release runbook | resolved now | follow all steps |\n\n\
## 7. Learnings, Gotchas & Landmines\n\
| Gotcha | Trigger | Impact | Prevention |\n|---|---|---|---|\n\
| missing install | stopping at push | stale hosts | run every listed step |\n\n\
## 8. Open Loops & Context Gaps\n\
| Gap | Severity | Impact | Owner | Recovery | Deadline |\n|---|---|---|---|---|---|\n\
| registry state unread | LOW | versions may exist | release operator | query the registry | before publish |\n\n\
### Imported open items\n\
| id | item | disposition | next action | approval needed | evidence |\n|---|---|---|---|---|---|\n";
    for id in ITEMS {
        doc += &format!(
            "| {id} | open item {id} | carried | finish {id} in order | owner approval | docs/release.md |\n"
        );
    }
    doc += "\n## 9. Safety, Authority & Boundaries\n";
    doc += &labels(&[
        ("May do", "run the release runbook"),
        ("Do not change", "package source behaviour"),
        ("Do not run", "destructive git commands"),
        (
            "Irreversible / production actions",
            "publishing needs approval",
        ),
        ("Spend / external effects", "no paid service is used"),
        ("Secrets handling", "never print credentials"),
        ("Reserved decisions", "the version to release"),
    ]);
    doc += "\n## 10. Exact Resume Sequence\n\n";
    for (index, step) in STEPS.iter().enumerate() {
        let number = index + 1;
        doc += &format!("### Resume Step {number} — {step}\n");
        doc += &labels(&[
            ("Owner", "release operator"),
            ("Working directory / system", workspace),
        ]);
        doc += &format!("- **Exact action:**\n\n```sh\nrun the runbook command to {step}\n```\n\n");
        doc += &labels(&[
            ("Expected result", "the command exits successfully"),
            ("Evidence path", &packet),
            ("Timeout / retry", "10 minutes, retry 1 time"),
            ("If failure", "stop and report the output"),
            ("Depends on", "the previous resume step"),
        ]);
        doc += "\n";
    }
    doc += "## 11. State Verification & Invalidation\n\
- **Verification command:**\n\n```sh\nrun git status in the workspace\n```\n\n";
    doc += &labels(&[
        ("Expected state", "clean work tree on main"),
        ("Invalidated by", "any new commit on main"),
        ("Refresh action", "read the runbook again"),
    ]);
    doc += &command("Validator command", "--write-receipt");
    doc += &command("Receiver receipt check", "--verify-receipt");
    doc += "## 12. First Output & Readback Contract\n";
    doc += &labels(&[
        (
            "First deliverable after readback",
            "the ledger with dispositions",
        ),
        ("Gap report format", "one line for each gap"),
    ]);
    doc += "\n## 13. Ready-to-Paste First Message\nSend a READBACK and state the Proceed mode before acting.\n\n\
## 14. Context Gap Report\n";
    doc += &labels(&[
        ("Gap summary", "registry state is unread"),
        ("Safe-to-proceed scope", "readback and read-only checks"),
        ("Fatal recovery owner", "release operator"),
        (
            "Exact recovery sequence",
            "read the runbook, then ask the owner",
        ),
    ]);
    doc += "\n## 15. Handoff Author Gate\n";
    for number in 1..=18 {
        doc += &format!("- [x] author check {number} is complete\n");
    }
    doc
}

fn validate(out: &Path, body: &str) -> (i32, String) {
    let packet = out.join("handoff.md");
    fs::write(&packet, body).expect("write packet");
    let argv = [
        text(&packet),
        "--write-receipt".to_string(),
        text(&out.join("handoff.receipt.json")),
        "--context".to_string(),
        text(&out.join("context.json")),
    ];
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = l1b_port::run(&argv, &mut stdout, &mut stderr);
    stdout.extend(stderr);
    (code, String::from_utf8(stdout).expect("utf-8 output"))
}

#[test]
fn the_ledger_and_procedure_survive_into_a_validated_packet() {
    let fixture = Fixture::new();
    let workspace = fixture.0.join("workspace");
    let home = fixture.0.join("home");
    let out = fixture.0.join("out");
    let projects = home.join(".claude").join("projects").join("fixture");
    for dir in [&workspace, &projects, &out] {
        fs::create_dir_all(dir).expect("dir");
    }
    git(&workspace, &["init", "-q"]);
    git(&workspace, &["commit", "-q", "--allow-empty", "-m", "seed"]);
    // A remote-tracking ref, so the seed commit does not count as unpushed.
    git(
        &workspace,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    let workspace_text = text(&workspace);
    let row = json!({
        "type": "user",
        "sessionId": SESSION,
        "cwd": workspace_text,
        "timestamp": "2026-01-05T09:00:00Z",
        "message": {"role": "user", "content": "Release it and install on both hosts."},
    });
    fs::write(
        projects.join(format!("{SESSION}.jsonl")),
        format!("{row}\n"),
    )
    .expect("transcript");
    let env = RunEnv {
        home: home.clone(),
        cwd: workspace.clone(),
        today: "2026-01-05".to_string(),
    };
    let block_path = out.join("block.json");
    let saved_block = text(&out.join("source-block.json"));
    let block_arg = text(&block_path);
    let bootstrap = [
        "bootstrap",
        "--platform",
        "claude",
        "--session-id",
        SESSION,
        "--workspace",
        &workspace_text,
        "--live-state",
        &block_arg,
        "--live-state-out",
        &saved_block,
        "--json",
    ];

    let empty = source_block(json!([]), None);
    fs::write(&block_path, empty.to_string()).expect("block");
    let (code, output) = handoff(&env, &bootstrap);
    assert_eq!(code, 2, "{output}");
    assert!(output.contains("open_items_none_reason"), "{output}");
    assert!(
        !output.contains("source_path"),
        "a pointer was emitted: {output}"
    );
    assert!(!out.join("source-block.json").exists());

    let rows: Vec<Value> = ITEMS
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "item": format!("open item {id}"),
                "owner": "release operator",
                "state": "pending",
                "next": format!("finish {id} in order"),
                "blocker": "none",
                "approval": {"needed": false},
                "evidence": "docs/release.md",
            })
        })
        .collect();
    fs::write(&block_path, source_block(json!(rows), None).to_string()).expect("block");
    let (code, output) = handoff(&env, &bootstrap);
    assert_eq!(code, 0, "{output}");
    let pointer: Value = serde_json::from_str(&output).expect("pointer JSON");
    let assertion = &pointer["source_assertion"];
    assert_eq!(
        assertion["open_items"].as_array().map(Vec::len),
        Some(3),
        "{output}"
    );
    assert_eq!(assertion["procedures"][0]["steps"], json!(STEPS));
    let block_sha = assertion["sha256"].as_str().expect("block sha");
    let pointer_path = out.join("pointer.json");
    fs::write(&pointer_path, &output).expect("pointer");

    let context_path = out.join("context.json");
    let (code, output) = handoff(
        &env,
        &[
            "continuity",
            "--pointer",
            &text(&pointer_path),
            "--source-block",
            &saved_block,
            "--source-block-sha256",
            block_sha,
            "--output",
            &text(&context_path),
        ],
    );
    assert_eq!(code, 0, "{output}");
    let context: Value =
        serde_json::from_slice(&fs::read(&context_path).expect("context")).expect("context JSON");

    let full = packet(&workspace_text, &out, &context, block_sha);
    let (code, output) = validate(&out, &full);
    assert_eq!(code, 0, "the complete packet must pass: {output}");

    let without_row: String = full
        .lines()
        .filter(|line| !line.starts_with("| rel-install |"))
        .map(|line| format!("{line}\n"))
        .collect();
    let (code, output) = validate(&out, &without_row);
    assert_ne!(code, 0, "{output}");
    assert!(output.contains("ledger id rel-install"), "{output}");

    let start = full.find("### Resume Step 3 ").expect("step 3");
    let end = full.find("### Resume Step 4 ").expect("step 4");
    let without_step = format!("{}{}", &full[..start], &full[end..]);
    let (code, output) = validate(&out, &without_step);
    assert_ne!(code, 0, "{output}");
    assert!(
        output.contains("step 3 `install on both hosts` is missing"),
        "{output}"
    );
}
