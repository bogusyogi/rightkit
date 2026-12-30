//! `OwnedView::find` and `read` of a view kept to hidden sessions, against a real child.
//!
//! `harness = false`: this program is its own companion. Started with the view argument it draws
//! nothing and answers reads.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use rightkit_tauri_shell::lifecycle;
use rightkit_tauri_shell::owned_view::{OwnedView, ViewOptions};

const NAME: &str = "a_view_for_hidden_sessions_serves_no_other";
const ARGUMENT: &str = "--view";
const GREETING: &[u8] = b"hello\n";
const WINDOW: u32 = 7;

static HIDDEN: AtomicBool = AtomicBool::new(false);
static VIEW: OwnedView = OwnedView::new(ViewOptions {
    argument: ARGUMENT,
    greeting: GREETING,
    thread: "view",
})
.only_when_hidden();

fn companion() {
    let mut input = std::io::stdin().lock();
    let mut greeting = [0; GREETING.len()];
    if input.read_exact(&mut greeting).is_err() {
        return;
    }
    let mut output = std::io::stdout().lock();
    let mut reply = |operation: u8, data: &[u8]| -> std::io::Result<()> {
        output.write_all(&[operation])?;
        output.write_all(&WINDOW.to_be_bytes())?;
        output.write_all(&(data.len() as u32).to_be_bytes())?;
        output.write_all(data)?;
        output.flush()
    };
    if reply(b'W', b"").is_err() {
        return;
    }
    let mut operation = [0];
    while input.read_exact(&mut operation).is_ok() {
        if reply(operation[0], b"ok").is_err() {
            return;
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == ARGUMENT) {
        return companion();
    }
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }
    lifecycle::set_owner_reveal(|| (HIDDEN.load(Ordering::SeqCst), true));
    let program = std::env::current_exe().expect("this program");
    let find = || VIEW.find(&program, |_, number| Some(number as isize), |_| true);
    let ok = Some(b"ok".to_vec());

    assert!(find().is_none(), "a visible session got a view");

    HIDDEN.store(true, Ordering::SeqCst);
    let (pid, window) = find().expect("a hidden session's view");
    assert_eq!(window, WINDOW as isize);
    assert_eq!(VIEW.read(pid, WINDOW, b'P'), ok);

    HIDDEN.store(false, Ordering::SeqCst);
    assert_eq!(VIEW.read(pid, WINDOW, b'P'), None, "a visible session read");
    HIDDEN.store(true, Ordering::SeqCst);
    assert_eq!(
        VIEW.read(pid, WINDOW, b'P'),
        ok,
        "the refusal dropped the view"
    );

    HIDDEN.store(false, Ordering::SeqCst);
    assert!(find().is_none(), "a visible session found the view");
    HIDDEN.store(true, Ordering::SeqCst);
    assert_eq!(
        VIEW.read(pid, WINDOW, b'P'),
        None,
        "the view outlived a visible session's find"
    );
    println!("test {NAME} ... ok");
}
