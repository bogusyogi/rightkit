//! Standard output that ends the program quietly when the reader has gone.

use std::io::Write;

/// Writes and flushes. A closed pipe exits 0; any other failure is reported as `program` and
/// exits 1.
pub fn write(program: &str, args: std::fmt::Arguments<'_>, newline: bool) {
    let mut out = std::io::stdout().lock();
    let result = out
        .write_fmt(args)
        .and_then(|()| {
            if newline {
                out.write_all(b"\n")
            } else {
                Ok(())
            }
        })
        .and_then(|()| out.flush());
    if let Err(error) = result {
        let closed = error.kind() == std::io::ErrorKind::BrokenPipe
            || matches!(error.raw_os_error(), Some(232 | 109));
        if closed {
            std::process::exit(0);
        }
        eprintln!("{program}: cannot write to stdout: {error}");
        std::process::exit(1);
    }
}

/// `{"error": …}`, with `code` when there is one.
pub fn error_body(message: &str, code: Option<&str>) -> serde_json::Value {
    match code {
        Some(code) => serde_json::json!({"error": message, "code": code}),
        None => serde_json::json!({"error": message}),
    }
}
