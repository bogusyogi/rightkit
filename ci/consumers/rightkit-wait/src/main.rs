use std::time::{Duration, Instant};

use rightkit_wait::named;

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let wait = named("consumer");
    check("the name is kept", wait.what() == "consumer");
    let step = Duration::from_millis(5);
    check("a met check returns at once", wait.poll_until(Instant::now() + step, step, || Some(1)) == Some(1));
    check("an unmet check ends at the deadline", wait.poll_until(Instant::now() + step, step, || None::<u8>).is_none());
    println!("OK rightkit-wait 0.1.0 (registry consumer, public API)");
}
