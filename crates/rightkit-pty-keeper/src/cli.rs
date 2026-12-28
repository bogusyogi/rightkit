use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::thread;

use rightkit_daemon::open_stream;

use crate::keeper::{allow, endpoint};

const USAGE: &str =
    "terminal allow|forbid|list|new <name> [cols rows]|resume <name> [cols rows]|close <name>";

/// The `terminal` command. `new` and `resume` answer `ok` or `no <reason>` on standard output and
/// then carry frames in and terminal bytes out, so a phone runs them over SSH without a PTY.
/// `allow` works only when typed at this computer. Returns the exit code.
pub fn cli(dir: &Path, args: &[String]) -> u8 {
    match run(dir, args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("terminal: {error}");
            1
        }
    }
}

fn run(dir: &Path, args: &[String]) -> io::Result<u8> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let request = match words[..] {
        ["allow"] => {
            if std::env::var_os("SSH_CONNECTION").is_some() || !io::stdin().is_terminal() {
                eprintln!("terminal: allow it in a terminal at this computer");
                return Ok(2);
            }
            allow(dir, true)?;
            return Ok(0);
        }
        ["forbid"] => {
            allow(dir, false)?;
            // With no keeper running there are no sessions to end.
            if open_stream(&endpoint(dir)?).is_ok() {
                return ask(dir, "forbid", false);
            }
            return Ok(0);
        }
        ["list"] => "list".to_owned(),
        ["close", name] => format!("close {name}"),
        [verb @ ("new" | "resume"), name] => format!("{verb} {name} 80 24"),
        [verb @ ("new" | "resume"), name, cols, rows] => format!("{verb} {name} {cols} {rows}"),
        _ => {
            eprintln!("{USAGE}");
            return Ok(64);
        }
    };
    let attach = matches!(words[0], "new" | "resume");
    ask(dir, &request, attach)
}

fn ask(dir: &Path, request: &str, attach: bool) -> io::Result<u8> {
    if request.contains('\n') {
        return Ok(64);
    }
    let mut stream = open_stream(&endpoint(dir)?)?;
    writeln!(stream.writer, "{request}")?;
    let mut out = io::stdout().lock();
    let mut reply = Vec::new();
    let mut byte = [0u8];
    while reply.len() < 1024 {
        stream.reader.read_exact(&mut byte)?;
        reply.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
    }
    out.write_all(&reply)?;
    out.flush()?;
    if !reply.starts_with(b"ok") {
        return Ok(2);
    }
    if attach {
        let mut writer = stream.writer;
        thread::spawn(move || {
            // Either end closing is a detach; the session stays.
            let _ = io::copy(&mut io::stdin().lock(), &mut writer);
            std::process::exit(0);
        });
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.reader.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            out.write_all(&chunk[..n])?;
            out.flush()?;
        }
    }
    Ok(0)
}
