pub use rightkit_context_store::pull::secret_check::*;
use rightkit_logs::secrets::{self, Shape};

const REDACTED: &str = "[redacted-secret]";

pub fn redact(text: &str) -> (String, usize) {
    let spans = find_spans(text);
    if spans.is_empty() {
        return (text.to_owned(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut count = 0;
    for span in spans {
        if span.start < cursor {
            continue;
        }
        out.push_str(&text[cursor..span.start]);
        out.push_str(REDACTED);
        cursor = span.end;
        count += 1;
    }
    out.push_str(&text[cursor..]);
    (out, count)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SecretAction {
    #[default]
    Refuse,
    Redact,
}

pub fn parse_action(value: &str) -> SecretAction {
    if value.trim().eq_ignore_ascii_case("redact") {
        SecretAction::Redact
    } else {
        SecretAction::Refuse
    }
}
