use std::io::{self, BufRead, BufReader, Read};

pub use rightkit_crypto::{ct_eq as same, wipe};
use rightkit_fs::digest::Sha256Hasher;

use crate::config;

pub const MAX_LINE: usize = 96 * 1024;
pub const OUTPUT_MAX: usize = 256 * 1024;
pub const RUN_MAX_SECS: u64 = 10 * 60;
pub const ISSUED_MAX_MS: u64 = 20 * 60 * 1000;

pub fn command_hash(id: &str, machine: &str, cwd: &str, program: &str, argv: &[String]) -> String {
    let mut ctx = Sha256Hasher::new();
    for part in [config().command_hash_tag, id, machine, cwd, program] {
        ctx.update(&(part.len() as u64).to_le_bytes());
        ctx.update(part.as_bytes());
    }
    for arg in argv {
        ctx.update(&(arg.len() as u64).to_le_bytes());
        ctx.update(arg.as_bytes());
    }
    ctx.finalize()
}

pub fn approval_message(
    computer: &str,
    phone: &str,
    request: &str,
    hash: &str,
    nonce: &str,
    expires_ms: u64,
) -> Vec<u8> {
    let expires = expires_ms.to_string();
    let mut out = Vec::new();
    for part in [
        config().approval_tag,
        computer,
        phone,
        request,
        hash,
        nonce,
        expires.as_str(),
    ] {
        out.extend_from_slice(&(part.len() as u64).to_le_bytes());
        out.extend_from_slice(part.as_bytes());
    }
    out
}

pub fn read_line(from: impl Read) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    BufReader::new(from.take(MAX_LINE as u64 + 1)).read_until(b'\n', &mut line)?;
    if line.len() > MAX_LINE {
        wipe(&mut line);
        return Err(io::Error::other("request line too long"));
    }
    while matches!(line.last(), Some(b'\n' | b'\r')) {
        line.pop();
    }
    Ok(line)
}

pub fn wipe_string(mut text: String) {
    // SAFETY: only zero bytes are written, which are valid UTF-8.
    wipe(unsafe { text.as_bytes_mut() });
}

pub fn refusal(code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({ "ok": false, "code": code, "message": message })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    /// Splits a sequence of length-prefixed fields back into its parts. Panics if the framing is
    /// broken, so a test that reads its output also proves the framing is exact.
    fn fields(bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let len = u64::from_le_bytes(rest[..8].try_into().unwrap()) as usize;
            out.push(String::from_utf8(rest[8..8 + len].to_vec()).unwrap());
            rest = &rest[8 + len..];
        }
        out
    }

    fn hash_of(id: &str, machine: &str, cwd: &str, program: &str, argv: &[&str]) -> String {
        let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
        command_hash(id, machine, cwd, program, &argv)
    }

    #[test]
    fn approval_message_lists_its_seven_fields_in_order() {
        crate::install_test_config();
        let msg = approval_message(
            "computer-1",
            "dev_phone",
            "req-abc",
            "hashhex",
            "noncehex",
            1_700_000_000_000,
        );
        assert_eq!(
            fields(&msg),
            vec![
                "test.approval.v1",
                "computer-1",
                "dev_phone",
                "req-abc",
                "hashhex",
                "noncehex",
                "1700000000000",
            ]
        );
    }

    #[test]
    fn approval_message_does_not_blur_adjacent_fields() {
        crate::install_test_config();
        assert_ne!(
            approval_message("ab", "c", "r", "h", "n", 1),
            approval_message("a", "bc", "r", "h", "n", 1)
        );
    }

    #[test]
    fn command_hash_is_64_hex_digits_and_repeatable() {
        crate::install_test_config();
        let first = hash_of(
            "req-1",
            "machine",
            r"C:\Windows\System32",
            r"C:\p\sort.exe",
            &["sort", "x"],
        );
        let second = hash_of(
            "req-1",
            "machine",
            r"C:\Windows\System32",
            r"C:\p\sort.exe",
            &["sort", "x"],
        );
        assert_eq!(first, second);
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn command_hash_changes_when_any_bound_field_changes() {
        crate::install_test_config();
        let base = hash_of("req-1", "machine", r"C:\w", r"C:\w\p.exe", &["a", "b"]);
        let changed = [
            hash_of("req-2", "machine", r"C:\w", r"C:\w\p.exe", &["a", "b"]),
            hash_of("req-1", "other", r"C:\w", r"C:\w\p.exe", &["a", "b"]),
            hash_of("req-1", "machine", r"D:\w", r"C:\w\p.exe", &["a", "b"]),
            hash_of("req-1", "machine", r"C:\w", r"C:\w\q.exe", &["a", "b"]),
            hash_of("req-1", "machine", r"C:\w", r"C:\w\p.exe", &["a"]),
            hash_of("req-1", "machine", r"C:\w", r"C:\w\p.exe", &["a", "c"]),
            hash_of("req-1", "machine", r"C:\w", r"C:\w\p.exe", &["b", "a"]),
        ];
        for hash in changed {
            assert_ne!(hash, base);
        }
    }

    #[test]
    fn command_hash_does_not_blur_field_or_argument_boundaries() {
        crate::install_test_config();
        assert_ne!(
            hash_of("ab", "c", "", "", &[]),
            hash_of("a", "bc", "", "", &[])
        );
        assert_ne!(
            hash_of("r", "m", "", "", &["ab", "c"]),
            hash_of("r", "m", "", "", &["a", "bc"])
        );
        assert_ne!(
            hash_of("r", "m", "", "", &[]),
            hash_of("r", "m", "", "", &[""])
        );
    }

    #[test]
    fn read_line_returns_the_first_line_without_its_terminator() {
        let line = read_line(&b"{\"op\":\"ping\"}\r\nsecond\n"[..]).unwrap();
        assert_eq!(line, b"{\"op\":\"ping\"}".to_vec());
    }

    #[test]
    fn read_line_returns_nothing_at_end_of_input() {
        assert_eq!(read_line(&b""[..]).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn read_line_strips_every_trailing_carriage_return_and_newline() {
        assert_eq!(read_line(&b"x\r\r\n"[..]).unwrap(), b"x".to_vec());
    }

    #[test]
    fn read_line_accepts_a_line_that_fills_the_limit_including_its_newline() {
        let mut data = vec![b'a'; MAX_LINE - 1];
        data.push(b'\n');
        assert_eq!(read_line(&data[..]).unwrap().len(), MAX_LINE - 1);
    }

    #[test]
    fn read_line_refuses_a_line_over_the_limit() {
        let mut data = vec![b'a'; MAX_LINE];
        data.push(b'\n');
        let err = read_line(&data[..]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
    }

    #[test]
    fn read_line_bounds_an_unterminated_flood() {
        let data = vec![b'a'; MAX_LINE * 4];
        assert!(read_line(&data[..]).is_err());
    }

    #[test]
    fn refusal_is_a_failed_reply_with_a_code_and_a_message() {
        assert_eq!(
            refusal("invalid", "no program"),
            serde_json::json!({ "ok": false, "code": "invalid", "message": "no program" })
        );
    }

    #[test]
    fn same_is_an_exact_byte_comparison() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"ab", b"abc"));
    }

    #[test]
    fn wipe_leaves_only_zero_bytes_of_the_same_length() {
        let mut secret = b"hunter2".to_vec();
        wipe(&mut secret);
        assert_eq!(secret, vec![0u8; 7]);
    }
}
