//! One `key=value` line per event, after a prefix the caller names:
//! `<prefix> level=<l> event=<e> <key>=<value>...`, quoting a value that is not plain ASCII.

use crate::RotatingTextWriter;

/// `value` as it is when plain, else quoted and escaped so it stays on one line.
pub fn quote_value(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_graphic() && c != '"' && c != '\\' && c != '=');
    if plain {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push('?'),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn format_line(prefix: &str, level: &str, event: &str, fields: &[(&str, &str)]) -> String {
    let mut line = format!(
        "{prefix} level={} event={}",
        quote_value(level),
        quote_value(event)
    );
    for (key, value) in fields {
        line.push(' ');
        line.push_str(key);
        line.push('=');
        line.push_str(&quote_value(value));
    }
    line
}

/// The line for a failed Win32 call.
pub fn failure_line(prefix: &str, op: &str, code: u32, message: &str, ctx: &str) -> String {
    let code_text = format!("0x{code:08X}");
    format_line(
        prefix,
        "error",
        "win32_failure",
        &[
            ("op", op),
            ("code", &code_text),
            ("msg", message.trim()),
            ("ctx", ctx),
        ],
    )
}

/// Writes `line` to `log`, and after a rotation that failed during the write adds a
/// `log_rotate_failed` line saying why. `stamp` starts that line with its time.
pub fn write_noting_rotation(
    log: &RotatingTextWriter,
    prefix: &str,
    line: &str,
    stamp: impl FnOnce() -> String,
) {
    let failed_before = log.status().failed_rotations;
    drop(log.write_line(line));
    let status = log.status();
    if status.failed_rotations > failed_before {
        let reason = status.last_error.unwrap_or_default();
        let note = format_line(prefix, "error", "log_rotate_failed", &[("reason", &reason)]);
        drop(log.write_line(&format!("ts={} {note}", stamp())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_values_are_unquoted() {
        assert_eq!(quote_value("EnumWindows"), "EnumWindows");
        assert_eq!(quote_value("0x80070005"), "0x80070005");
    }

    #[test]
    fn spaces_quotes_and_newlines_are_escaped() {
        assert_eq!(quote_value(""), "\"\"");
        assert_eq!(quote_value("a b"), "\"a b\"");
        assert_eq!(quote_value("say \"hi\"\r\n"), "\"say \\\"hi\\\"\\r\\n\"");
        assert_eq!(quote_value("\\\\.\\DISPLAY1"), "\"\\\\\\\\.\\\\DISPLAY1\"");
    }

    #[test]
    fn failure_line_is_single_structured_line() {
        let line = failure_line(
            "host",
            "CreateWindowExW",
            0x8007_0005,
            "Access is denied.\r\n",
            "monitor=\\\\.\\DISPLAY2",
        );
        assert_eq!(
            line,
            "host level=error event=win32_failure op=CreateWindowExW \
             code=0x80070005 msg=\"Access is denied.\" ctx=\"monitor=\\\\\\\\.\\\\DISPLAY2\""
        );
        assert!(!line.contains('\n') && !line.contains('\r'));
    }
}
