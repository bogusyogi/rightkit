//! A killed host takes an unsandboxed operator process with it, job-control process groups
//! included (CodeRight #448). The host is this test binary run again (`RK_HOST_CHANNEL`).

use rightkit_agent_coding_tools::process_launch::LocalProcessLaunchAdapter;
use rightkit_sandbox::execution::{
    CommandLaunchSpec, ExecutionChannel, ProcessLaunchAdapter, ProcessLaunchContext,
};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CHANNEL: &str = "RK_HOST_CHANNEL";
const TAG: &str = "RK_HOST_TAG";

/// The pids of the two jobs tagged `tag`.
fn jobs(tag: &str) -> Vec<i32> {
    let wanted = [format!("sleep 300.{tag}1"), format!("sleep 300.{tag}2")];
    let output = Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=,args="])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, args) = line.trim_start().split_once(' ')?;
            wanted
                .iter()
                .any(|job| args.trim() == job)
                .then(|| pid.parse().ok())?
        })
        .collect()
}

#[tokio::test]
async fn host_role() {
    let Ok(channel) = std::env::var(CHANNEL) else {
        return;
    };
    let tag = std::env::var(TAG).expect("tag");
    assert!(rightkit_agent_coding_tools::shell::set_anchor_children_to_parent(true));
    let cwd = std::env::temp_dir().display().to_string();
    let spec = CommandLaunchSpec {
        program: "bash".into(),
        // `set -m` gives each job a process group of its own, as an interactive shell does.
        argv: vec![
            "-c".into(),
            format!("set -m; sleep 300.{tag}1 & sleep 300.{tag}2 & wait"),
        ],
        cwd: cwd.clone(),
        context: ProcessLaunchContext {
            workspace_root: cwd,
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        },
        env: Vec::new(),
    };
    let channel = match channel.as_str() {
        "pty" => ExecutionChannel::Pty(Default::default()),
        _ => ExecutionChannel::Pipe,
    };
    let _child = LocalProcessLaunchAdapter
        .spawn_channel(spec, channel)
        .await
        .expect("launch");
    println!("\nlaunched");
    tokio::time::sleep(Duration::from_secs(600)).await;
}

fn kill_the_host_and_expect_no_job(channel: &str, tag: String) {
    let mut host = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "operator_process_dies_with_host::host_role",
            "--nocapture",
        ])
        .env(CHANNEL, channel)
        .env(TAG, &tag)
        .stdout(Stdio::piped())
        .spawn()
        .expect("host starts");
    let mut lines = BufReader::new(host.stdout.take().expect("stdout")).lines();
    let launched = lines.any(|line| line.is_ok_and(|line| line == "launched"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while launched && jobs(&tag).len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let running = jobs(&tag).len();
    // The terminal's watch learns of a job at its next look, every 250 ms (`tie_session_to_parent`).
    std::thread::sleep(Duration::from_millis(750));
    // `Child::kill` is SIGKILL: the host gets no chance to clean up.
    host.kill().expect("kill the host");
    let _ = host.wait();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !jobs(&tag).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let left = jobs(&tag);
    for pid in &left {
        // SAFETY: a pid just listed with this test's own tag.
        unsafe { libc::kill(*pid, libc::SIGKILL) };
    }
    assert!(launched, "the host did not launch");
    assert_eq!(running, 2, "both jobs run before the kill");
    assert!(left.is_empty(), "jobs outlived the killed host: {left:?}");
}

#[test]
fn a_killed_host_leaves_no_job_of_a_piped_operator_process() {
    kill_the_host_and_expect_no_job("pipe", format!("{}71", std::process::id()));
}

#[test]
fn a_killed_host_leaves_no_job_of_an_operator_terminal() {
    kill_the_host_and_expect_no_job("pty", format!("{}72", std::process::id()));
}
