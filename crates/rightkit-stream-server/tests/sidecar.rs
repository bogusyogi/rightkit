//! The supervisor against a sidecar that goes wrong once, then behaves. No test harness: this program is also the
//! sidecar, which it is when it is started with `--cache-dir`. The directory's name says what goes wrong, and a file in
//! it that the first start has already happened.
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_stream_server::{ClientLimits, StreamServer};
use serde_json::{json, Value};

fn sidecar(dir: &Path) -> std::io::Result<()> {
    let fault = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let marker = dir.join("started");
    let first = !marker.exists();
    std::fs::write(&marker, b"")?;
    let mut out = std::io::stdout();
    writeln!(out, r#"{{"ready":true,"port":1}}"#)?;
    out.flush()?;
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        if request["cmd"] == "shutdown" {
            break;
        }
        if first {
            if fault.starts_with("endless-line") {
                // Past what a reader discards while looking for the end of a line.
                let chunk = vec![b'a'; 1 << 20];
                for _ in 0..70 {
                    if out.write_all(&chunk).is_err() {
                        break;
                    }
                }
                continue;
            }
            if fault.starts_with("closed-output") {
                break;
            }
            if fault.starts_with("silent-open") {
                continue;
            }
            out.write_all(b"\xff\xfe\n{not json\n")?;
        }
        writeln!(
            out,
            "{}",
            json!({"id": request["id"], "ok": {"lease": "0".repeat(64), "fileName": "a.mkv", "length": 1}})
        )?;
        out.flush()?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments
        .next()
        .is_some_and(|a| a.to_str() == Some("--cache-dir"))
    {
        let dir = PathBuf::from(arguments.next().ok_or("no cache directory")?);
        return Ok(sidecar(&dir)?);
    }
    let hash = "a".repeat(40);
    // what goes wrong on the first lease, whether that lease fails
    for (fault, fails) in [
        ("bad-bytes", false),
        ("endless-line", true),
        ("closed-output", true),
        ("silent-open", true),
    ] {
        let dir = std::env::temp_dir().join(format!("{fault}-rk-stream-{}", std::process::id()));
        let streams = StreamServer::new(
            std::env::current_exe()?,
            dir.clone(),
            ClientLimits {
                idle_stop: Duration::from_secs(600),
                open_timeout: Duration::from_secs(15),
            },
        );
        let first = streams.lease(&hash, None, &[]);
        assert_eq!(first.is_err(), fails, "{fault}: {first:?}");
        let next = streams.lease(&hash, None, &[]);
        assert!(next.is_ok(), "{fault}: {next:?}");
        assert!(streams.is_running(), "{fault}");
        streams.shutdown();
        std::fs::remove_dir_all(&dir)?;
        println!("pass {fault}");
    }
    Ok(())
}
