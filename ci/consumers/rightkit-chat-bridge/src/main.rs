//! Registry consumer for rightkit-chat-bridge 0.2.16: builds against the published API only.
use rightkit_app_host::{install, AppHost};
use rightkit_chat_bridge::chat::brand::{brand, branded};
use rightkit_chat_bridge::chat::codex_hook::{self, HookOutcome};
use rightkit_chat_bridge::chat::envelope::{
    body_marker, chatgpt_header, plain_label, wake_line_from,
};
use rightkit_chat_bridge::chat::links::Link;
use rightkit_chat_bridge::chat::local_identity;
use rightkit_chat_bridge::chat::store::{ReplyRoute, Store};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const STATE_ENV: &str = "RIGHTKIT_CHAT_CONSUMER_STATE";
const THREAD: &str = "01a26ae1-af48-7211-959e-5a938477f80f";
const SENDER: &str = "sender-chat";
const MESSAGE: &str = "a2b1dd6a-8434-4df8-9518-97ccf177eeac";

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

struct Host(PathBuf);

impl AppHost for Host {
    fn state_root(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970")
}

/// One Codex hook run as Codex starts it: the payload on stdin, the output read from stdout. The
/// hook is the library's own entry point, so the run is a second process of this program.
fn hook_run(state: &Path, transcript: &Path) -> String {
    let payload = serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": THREAD,
        "transcript_path": transcript.to_string_lossy(),
        "prompt": "wake",
    });
    let mut child = Command::new(std::env::current_exe().expect("this program"))
        .arg("--codex-hook")
        .env(STATE_ENV, state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the hook run starts");
    {
        let mut stdin = child.stdin.take().expect("hook stdin");
        stdin
            .write_all(payload.to_string().as_bytes())
            .expect("the payload is written");
    }
    let done = child.wait_with_output().expect("the hook run ends");
    String::from_utf8_lossy(&done.stdout).into_owned()
}

/// Make the emitted body look claimed `secs` seconds ago: its `.sent` file carries the claim time.
fn age_sent(state: &Path, secs: u64) {
    let claimed = state.join("chat/codex-inbox").join(THREAD).join("claimed");
    let claimed_at = now().as_secs() - secs;
    for entry in std::fs::read_dir(&claimed)
        .expect("the claimed folder")
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(MESSAGE) && name.ends_with(".sent") {
            let older = claimed.join(format!("{MESSAGE}.{claimed_at}.sent"));
            std::fs::rename(entry.path(), older).expect("the file is aged");
        }
    }
}

fn states(store: &Store) -> Vec<String> {
    store
        .receipts_after(SENDER, 0)
        .into_iter()
        .filter(|update| update.msg_id == MESSAGE)
        .map(|update| update.state)
        .collect()
}

/// The hidden Codex delivery: the body waits in the hook inbox and only a wake line reaches the
/// chat. A hook run whose output the harness does not take leaves the body retrievable and the
/// sender's receipt short of `picked-up`; once the output is in the transcript the sender gets
/// `picked-up`, and the body is never handed over again.
fn hidden_codex_delivery(state: &Path) {
    let store = Store::new(state);
    let me = local_identity(&store).expect("this computer's name").alias;
    let route: ReplyRoute = serde_json::from_value(serde_json::json!({
        "msgId": MESSAGE,
        "fromDevice": me,
        "fromSession": SENDER,
        "toSession": THREAD,
        "createdMs": now().as_millis() as u64,
    }))
    .expect("a reply route");
    store.save_reply_route(&route).expect("the route is saved");
    let body = format!(
        "[{} from the sender{}rightkit chat reply {MESSAGE} --stdin]\nthe body",
        brand().chat_label(),
        body_marker(MESSAGE)
    );
    codex_hook::enqueue(THREAD, MESSAGE, &body).expect("the body waits in the hook inbox");
    // The chat's rollout holds the one-line wake and nothing else.
    let transcript = state.join(format!("rollout-{THREAD}.jsonl"));
    let wake = serde_json::json!({ "prompt": wake_line_from("the sender", MESSAGE) });
    std::fs::write(&transcript, format!("{wake}\n")).expect("the rollout is written");

    let output = hook_run(state, &transcript);
    check(
        output.contains(&body_marker(MESSAGE)),
        "the hook run writes the body, header first",
    );
    check(
        codex_hook::outcome(THREAD, MESSAGE) == Some(HookOutcome::Sent),
        "the hook records the body as emitted",
    );
    check(
        states(&store) == ["seen"],
        "the sender is told the hook handed it over, not picked-up",
    );
    let again = hook_run(state, &transcript);
    check(
        !again.contains(&body_marker(MESSAGE)) && !states(&store).contains(&"picked-up".into()),
        "the wake line in the rollout is not the body: a later run neither confirms nor repeats it",
    );
    check(
        codex_hook::unconfirmed(THREAD).is_empty(),
        "a body emitted moments ago is not yet called unconfirmed",
    );

    // The harness never took the output: the rollout still has only the wake line.
    age_sent(state, 600);
    let lost = codex_hook::unconfirmed(THREAD);
    check(
        lost.len() == 1 && lost[0].id == MESSAGE && lost[0].text.contains(&body_marker(MESSAGE)),
        "an emitted body the transcript does not show can be read back, text and id",
    );
    let resent = hook_run(state, &transcript);
    check(
        resent.contains(&body_marker(MESSAGE)),
        "the next hook run hands the unconfirmed body over again",
    );
    check(
        !states(&store).contains(&"picked-up".into()),
        "the sender still has no picked-up for a body the transcript never showed",
    );

    // This time the harness takes the output: it is in the rollout.
    let taken = serde_json::json!({ "context": resent.trim() });
    let mut rollout = std::fs::OpenOptions::new()
        .append(true)
        .open(&transcript)
        .expect("the rollout opens");
    writeln!(rollout, "{taken}").expect("the output is in the rollout");
    drop(rollout);
    let confirming = hook_run(state, &transcript);
    check(
        states(&store) == ["seen", "picked-up"],
        "the sender gets picked-up once the transcript carries the message header",
    );
    check(
        !confirming.contains(&body_marker(MESSAGE)) && codex_hook::unconfirmed(THREAD).is_empty(),
        "a confirmed body is no longer unconfirmed",
    );
    age_sent(state, 1200);
    let last = hook_run(state, &transcript);
    check(
        !last.contains(&body_marker(MESSAGE)),
        "a confirmed body is never handed over again",
    );
}

fn main() {
    // The hook run `hook_run` starts: Codex runs the library's entry point as its own process.
    if std::env::args().nth(1).as_deref() == Some("--codex-hook") {
        let state = std::env::var_os(STATE_ENV).expect("the state folder");
        install(Box::new(Host(PathBuf::from(state))));
        std::process::exit(codex_hook::run_hook());
    }
    let state = std::env::temp_dir().join(format!("rightkit-chat-consumer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(&state).expect("a state folder");
    check(
        install(Box::new(Host(state.clone()))),
        "the app installs its state folder as the host's",
    );
    check(
        brand().product == "RightKit" && brand().cli == "rightkit",
        "the default display names are product-neutral",
    );
    check(
        brand().envelope_domain == "pulse-chat/envelope/v1",
        "the default wire identifier is the one existing installs use",
    );
    check(
        branded("`@cli@ chat peers`") == "`rightkit chat peers`",
        "branded text fills the command name",
    );
    let link: Link = serde_json::from_value(serde_json::json!({"device": "d", "ssh": "h"}))
        .expect("a link with defaults");
    check(
        link.cli == "rightkit" && link.shell == "posix",
        "a link defaults to the brand's command on PATH",
    );
    check(
        plain_label("a \"b\" <c>", 20) == "a b c",
        "labels carry no quotes or markup",
    );
    check(
        chatgpt_header(MESSAGE).contains(&body_marker(MESSAGE)),
        "a ChatGPT message's header carries the marker a hidden Codex delivery is confirmed by",
    );
    hidden_codex_delivery(&state);
    let _ = std::fs::remove_dir_all(&state);
    println!("rightkit-chat-bridge consumer: all checks passed");
}
