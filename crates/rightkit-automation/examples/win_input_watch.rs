//! Windows: start and drop the owner-input watch by its public entry point, over and over, then read
//! the clipboard. Prints counts and lengths only, never what was typed or copied. Exit code 1 when a
//! check fails.
//!
//! Needs an interactive desktop. The clipboard part needs feature `desktop-context`.

#[cfg(windows)]
fn main() {
    use rightkit_automation::{InputWatch, SystemInputWatch};
    use std::time::{Duration, Instant};

    let mut failed = false;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("[{}] {name}: {detail}", if ok { "ok" } else { "FAIL" });
        failed |= !ok;
    };

    // A drop that did not end the hook thread would keep the only permit, and the next start would
    // report unknown.
    let mut slowest = Duration::ZERO;
    let mut unknown = 0;
    for _ in 0..50 {
        let begun = Instant::now();
        let watch = SystemInputWatch::start();
        unknown += usize::from(watch.count().is_none());
        drop(watch);
        slowest = slowest.max(begun.elapsed());
    }
    check(
        "50 starts, each right after a drop",
        unknown == 0,
        format!("{unknown} unknown, slowest start and drop {slowest:?}"),
    );

    let first = SystemInputWatch::start();
    let second = SystemInputWatch::start();
    check(
        "a second watch while one lives",
        first.count().is_some() && second.count().is_none(),
        format!("first {:?}, second {:?}", first.count(), second.count()),
    );
    drop(second);
    check(
        "the first watch after the second is dropped",
        first.count().is_some(),
        format!("{:?}", first.count()),
    );
    let before = first.count();
    println!("[note] move the mouse or press a key within 5 s");
    std::thread::sleep(Duration::from_secs(5));
    println!("[note] count {before:?} -> {:?}", first.count());
    drop(first);

    #[cfg(feature = "desktop-context")]
    {
        let text = rightkit_automation::desktop::windows::read_clipboard_text();
        println!(
            "[note] clipboard text: {:?} characters",
            text.map(|text| text.chars().count())
        );
    }

    std::process::exit(i32::from(failed));
}

#[cfg(not(windows))]
fn main() {}
