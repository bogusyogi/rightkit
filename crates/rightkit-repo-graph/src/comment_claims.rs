//! Native port of `blueprint/src/lib/comment-claims.mjs` (D27).
//!
//! NOTE, WHY, HACK, TODO, deprecation and ownership comments become relational claims bound to
//! the smallest enclosing symbol. Their instruction policy stays `data_only`: repository comments
//! are data, never instructions.

use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

pub const COMMENT_CLAIM_KINDS: [&str; 6] = ["NOTE", "WHY", "HACK", "TODO", "DEPRECATED", "OWNER"];

static STRIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^//|^#|^/\*|\*/$|^\s*\*?\s?").expect("comment strip pattern")
});
static KIND_PATTERNS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        ("TODO", r"(?i)\bTODO(?:\(([^)]+)\))?\s*:\s*(.+)$"),
        ("HACK", r"(?i)\bHACK(?:\(([^)]+)\))?\s*:\s*(.+)$"),
        ("NOTE", r"(?i)\bNOTE(?:\(([^)]+)\))?\s*:\s*(.+)$"),
        ("WHY", r"(?i)\bWHY(?:\(([^)]+)\))?\s*:\s*(.+)$"),
        ("DEPRECATED", r"(?i)\bdeprecated(?:\s*:\s*(.+))?"),
        ("OWNER", r"(?i)\bowner\s*[:=]\s*(.+)$"),
    ]
    .into_iter()
    .map(|(kind, pattern)| (kind, Regex::new(pattern).expect("comment claim pattern")))
    .collect()
});

/// Lowercase hex SHA-1 (the digest of the legacy claim ids).
fn sha1_hex(input: &[u8]) -> String {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut message = input.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((input.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut words = [0u32; 80];
        for (index, word) in block.chunks(4).enumerate() {
            words[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..80 {
            words[index] =
                (words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16])
                    .rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (index, word) in words.iter().enumerate() {
            let (mix, constant) = match index {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(mix)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

/// The claims one comment makes: one per matching kind, each with a stable id from its path,
/// line, kind and body. `enclosing_symbol_id` binds the claim to the smallest enclosing symbol.
pub fn extract_comment_claims(
    text: &str,
    path: &str,
    line: u64,
    enclosing_symbol_id: Option<&str>,
) -> Vec<Value> {
    let clean = STRIP.replace_all(text, "").trim().to_owned();
    let mut claims = Vec::new();
    for (kind, pattern) in KIND_PATTERNS.iter() {
        let Some(captures) = pattern.captures(&clean) else {
            continue;
        };
        let first = captures
            .get(1)
            .map(|group| group.as_str().trim().to_owned());
        let body = captures
            .get(2)
            .or_else(|| captures.get(1))
            .map_or(clean.as_str(), |group| group.as_str())
            .trim()
            .to_owned();
        let id_digest = sha1_hex(format!("{path}:{line}:{kind}:{body}").as_bytes());
        claims.push(json!({
            "id": format!("claim:{}", &id_digest[..16]),
            "documentId": format!("comment:{path}:{line}"),
            "source": path,
            "line": line,
            "status": "implemented",
            "sha1": sha1_hex(clean.as_bytes()),
            "edges": [{
                "kind": "COMMENT_CLAIM", "claimKind": kind, "owner": first, "body": body,
                "enclosingSymbolId": enclosing_symbol_id, "lifecycle": "data_only",
                "span": {"startLine": line, "endLine": line},
            }],
        }));
    }
    claims
}
