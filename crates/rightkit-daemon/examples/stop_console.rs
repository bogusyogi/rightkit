//! Waits for a stop signal, takes the given time to stop, and writes each step to a file, because a
//! closed console can no longer be printed to.
//!
//! `stop_console <report file> <stop time in ms>`: run it in a console of its own and close the window.
//! With a stop time under 5 s the report must end with a `stopped` line.

use rightkit_daemon::stop::{stop_on_signals, StopSource};
use std::fs::File;
use std::io::Write;
use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(report), Some(Ok(stop_ms))) = (args.next(), args.next().map(|ms| ms.parse::<u64>()))
    else {
        eprintln!("usage: stop_console <report file> <stop time in ms>");
        std::process::exit(2);
    };
    let mut report = File::create_new(report)?;
    let source = StopSource::new();
    let _signals = stop_on_signals(&source)?;
    writeln!(report, "ready, process {}", std::process::id())?;
    println!("ready: close this window, or press Ctrl+C");

    let Some(cause) = source.token().wait(Duration::from_secs(120)) else {
        writeln!(report, "no signal in 120 s")?;
        std::process::exit(1);
    };
    let begun = Instant::now();
    writeln!(report, "signal: {cause:?}")?;
    std::thread::sleep(Duration::from_millis(stop_ms));
    writeln!(report, "stopped after {} ms", begun.elapsed().as_millis())
}
