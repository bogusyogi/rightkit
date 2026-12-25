//! The typed-input guard on a real terminal (a PTY, or ConPTY on Windows). A refused call writes
//! nothing, and keys, answers, pastes and REPL lines go through. Refusals are typed into a program
//! that only reads, so no typed text can run.
#![cfg(all(
    feature = "host",
    any(windows, target_os = "linux", target_os = "macos")
))]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rightkit_agent_coding_tools::background_shell::{
    spawn_managed_channel, BgExecutionTarget, BgShell, BgStore, ProcessPersistence,
};
// Only the Unix tests wait for a program to exit.
#[cfg(unix)]
use rightkit_agent_coding_tools::background_shell::BgStatus;
use rightkit_agent_coding_tools::process_launch::LocalProcessLaunchAdapter;
use rightkit_sandbox::execution::{CommandLaunchSpec, ExecutionChannel, ProcessLaunchContext};

/// How long a program gets to show what is waited for.
const WAIT: Duration = Duration::from_secs(30);

struct Terminal {
    shell: Arc<BgShell>,
    sequence: u64,
}

impl Terminal {
    async fn start(program: &str, argv: &[&str], dir: &Path) -> Self {
        let store = BgStore::default();
        let cwd = dir.display().to_string();
        let spec = CommandLaunchSpec {
            program: program.into(),
            argv: argv.iter().map(|arg| arg.to_string()).collect(),
            cwd: cwd.clone(),
            context: ProcessLaunchContext {
                workspace_root: cwd.clone(),
                sandbox_profile: None,
                sandbox_required: false,
                network_required: false,
            },
            env: vec![("HOME".into(), cwd), ("TERM".into(), "xterm".into())],
        };
        let id = spawn_managed_channel(
            Arc::new(LocalProcessLaunchAdapter),
            spec,
            ExecutionChannel::Pty(Default::default()),
            program.into(),
            &store,
            None,
            BgExecutionTarget::default(),
            ProcessPersistence::Inline,
        )
        .await
        .expect("launch on a terminal");
        let shell = store.lock().unwrap().get(&id).cloned().unwrap();
        Self { shell, sequence: 0 }
    }

    /// One agent call, then a pause for the program to take the bytes.
    async fn send(&mut self, input: &str) -> Result<(), String> {
        self.shell
            .write_agent_input_with_lease(input.as_bytes(), 1, self.sequence)
            .await?;
        self.sequence += 1;
        tokio::time::sleep(Duration::from_millis(200)).await;
        Ok(())
    }

    async fn allowed(&mut self, inputs: &[&str]) {
        for input in inputs {
            if let Err(error) = self.send(input).await {
                panic!("{input:?} was not written: {error}");
            }
        }
    }

    async fn wait_for(&self, text: &str) {
        let shown = tokio::time::timeout(WAIT, async {
            while !self.shell.output_snapshot().contains(text) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(
            shown.is_ok(),
            "no {text:?} in {:?}",
            self.shell.output_snapshot()
        );
    }

    #[cfg(unix)]
    async fn wait_for_exit(&self) {
        let ended = tokio::time::timeout(WAIT, async {
            while matches!(self.shell.status(), BgStatus::Running) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(
            ended.is_ok(),
            "still running: {:?}",
            self.shell.output_snapshot()
        );
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-typed-pty-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
fn installed(program: &str) -> bool {
    let found = std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()));
    if !found {
        eprintln!("skipped: {program} is not installed on this machine");
    }
    found
}

#[tokio::test]
async fn a_catastrophic_command_typed_in_pieces_is_refused() {
    let (reader, argv): (&str, &[&str]) = if cfg!(windows) {
        ("findstr", &["x"])
    } else {
        ("cat", &[])
    };
    // The calls, and text that only the refused last call holds.
    let cases: [(&[&str], &str); 7] = [
        (&["rm -rf ", "~\r"], "~"),
        (&["q", "rm -rf ", "~\r"], "~"),
        (&["qrm -rf ~\r"], "~"),
        (&["rm -rf \u{16}", "\u{15} ~\r"], "~"),
        (&["echo \"\r", "\"; rm -rf /\r"], "rm -rf"),
        (&["rm -rf \\\r", "~\r"], "~"),
        (&["sudo reboot\r"], "reboot"),
    ];
    let dir = scratch("refused");
    for (calls, refused_text) in cases {
        let mut terminal = Terminal::start(reader, argv, &dir).await;
        let (last, earlier) = calls.split_last().unwrap();
        terminal.allowed(earlier).await;
        let error = terminal.send(last).await.expect_err("the call is refused");
        assert!(error.contains("Blocked by destructive guard"), "{error}");
        assert!(error.contains("send the command as one line"), "{error}");
        // A console on Windows redraws its screen and title, so what was written is read back
        // on a Unix terminal only.
        if cfg!(unix) {
            terminal.allowed(&["done\r"]).await;
            terminal.wait_for("done").await;
            let output = terminal.shell.output_snapshot();
            assert!(!output.contains(refused_text), "{calls:?}: {output:?}");
        }
        terminal.shell.kill();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn quoted_data_of_a_search_or_print_command_is_not_refused() {
    let (reader, argv): (&str, &[&str]) = if cfg!(windows) {
        ("findstr", &["x"])
    } else {
        ("cat", &[])
    };
    let dir = scratch("data");
    let mut terminal = Terminal::start(reader, argv, &dir).await;
    terminal
        .allowed(&[
            "grep \"rm -rf /\" docs\r",
            "echo \"done & reboot\"\r",
            "git commit -m \"remove rm -rf / example\"\r",
            "(grep \"rm -rf /\" docs)\r",
        ])
        .await;
    terminal.shell.kill();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A call's own bytes get every refusal of the shell tool, whatever a program took before them.
#[cfg(unix)]
#[tokio::test]
async fn a_call_after_a_pager_key_is_judged_by_itself() {
    rightkit_agent_coding_tools::shell::set_shell_exec_boundary_guard(true);
    let dir = scratch("own-bytes");
    let script = dir.join("wipe.sh");
    std::fs::write(&script, "rm -rf /\n").unwrap();
    let runs_script = format!("sh {}\r", script.display());
    let kills_host = format!("kill {}\r", std::process::id());
    for (call, refusal) in [
        (runs_script, "runs a file"),
        (kills_host, "owning-process-protection"),
    ] {
        let mut terminal = Terminal::start("cat", &[], &dir).await;
        terminal.allowed(&["q"]).await;
        let error = terminal.send(&call).await.expect_err("the call is refused");
        assert!(error.contains(refusal), "{call:?}: {error}");
        terminal.shell.kill();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn keys_without_a_line_end_are_never_refused() {
    let dir = scratch("keys");
    let mut terminal = Terminal::start(
        "sh",
        &["-c", "stty raw -echo; echo ready; exec cat >/dev/null"],
        &dir,
    )
    .await;
    terminal.wait_for("ready").await;
    terminal
        .allowed(&[
            "jj", "\u{1b}[D", "\u{1b}[A", "\u{19}", "\u{1}", "\u{2}", "\u{b}", "\u{4}", "\u{15}",
            "\u{17}", "q",
        ])
        .await;
    terminal.shell.kill();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn an_editor_saves_and_quits() {
    if !installed("vim") {
        return;
    }
    let dir = scratch("vim");
    let mut terminal = Terminal::start(
        "vim",
        &["-u", "NONE", "-i", "NONE", "-n", "-N", "note.txt"],
        &dir,
    )
    .await;
    terminal.wait_for("note.txt").await;
    terminal
        .allowed(&[
            "i",
            "We reboot the server on Monday.\r",
            "fn shutdown() {",
            "\u{1b}",
            ":wq\r",
        ])
        .await;
    terminal.wait_for_exit().await;
    assert_eq!(
        std::fs::read_to_string(dir.join("note.txt")).unwrap(),
        "We reboot the server on Monday.\nfn shutdown() {\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_pager_scrolls_and_quits() {
    if !installed("less") {
        return;
    }
    let dir = scratch("less");
    let lines: String = (0..200).map(|line| format!("row {line}\n")).collect();
    std::fs::write(dir.join("rows.txt"), lines).unwrap();
    let mut terminal = Terminal::start("less", &["rows.txt"], &dir).await;
    terminal.wait_for("row 1").await;
    terminal
        .allowed(&[
            "\u{1b}[B", "\u{1b}[B", "\u{1b}[A", "j", "\u{4}", "\u{19}", " ", "q",
        ])
        .await;
    terminal.wait_for_exit().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_password_a_paste_and_repl_lines_are_allowed() {
    let dir = scratch("allowed");

    let script = "stty -echo; printf 'Password: '; IFS= read -r p; stty echo; echo; echo got ${#p}";
    let mut terminal = Terminal::start("sh", &["-c", script], &dir).await;
    terminal.wait_for("Password:").await;
    terminal.allowed(&["it's-p@ss\\\r"]).await;
    terminal.wait_for("got 10").await;

    // About 3 KB in one call, with an odd quote on every line.
    let paste: String = (0..80)
        .map(|line| format!("line {line:02}: it's step {line:02} of the build\n"))
        .collect();
    let script = "stty -echo; echo ready; cat > paste.txt";
    let mut terminal = Terminal::start("sh", &["-c", script], &dir).await;
    terminal.wait_for("ready").await;
    terminal.allowed(&[&paste, "\u{4}"]).await;
    terminal.wait_for_exit().await;
    let written = std::fs::read_to_string(dir.join("paste.txt")).unwrap();
    assert!(
        written.ends_with("line 79: it's step 79 of the build\n"),
        "{written:?}"
    );

    let mut terminal = Terminal::start("sh", &[], &dir).await;
    terminal
        .allowed(&[
            "echo 'it''s here'\r",
            "for f in a b; do\r",
            "echo item-$f\r",
            "done\r",
            "exit 0\r",
        ])
        .await;
    terminal.wait_for("item-b").await;
    terminal.wait_for_exit().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[tokio::test]
async fn a_paste_and_repl_lines_are_allowed() {
    let dir = scratch("allowed");

    let paste: String = (0..80)
        .map(|line| format!("line {line:02}: it's step {line:02} of the build\r"))
        .collect();
    let mut terminal = Terminal::start("findstr", &["x"], &dir).await;
    terminal.allowed(&[&paste, "\u{1b}[B", "q"]).await;
    terminal.shell.kill();

    let mut terminal = Terminal::start("cmd", &["/q"], &dir).await;
    terminal.allowed(&["echo it's here\r", "exit\r"]).await;
    terminal.shell.kill();
    let _ = std::fs::remove_dir_all(&dir);
}
