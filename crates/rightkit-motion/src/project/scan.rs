//! A tolerant tag scanner for a composition's HTML. It is not an HTML parser.
//!
//! Script and style bodies and comments are removed first, so a tag that appears inside a string
//! or a comment is not read as a tag. Tag and attribute names are lower-cased. Attribute values
//! are taken as written, with or without quotes.

use std::collections::BTreeMap;

/// One start tag: its lower-case name and its attributes (lower-case names, last value wins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub attrs: BTreeMap<String, String>,
}

/// Removes comments and the bodies of `<script>` and `<style>`. The opening tag of a script or
/// style stays, so its `src` is still read. An unclosed script or style ends the scan at that point.
fn strip_opaque(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while i < html.len() {
        let rest = &lower[i..];
        if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(end) => i += end + 3,
                None => break,
            }
            continue;
        }
        let raw = ["script", "style"].iter().find(|t| {
            rest.starts_with(&format!("<{t}"))
                && rest[t.len() + 1..].starts_with(|c: char| c == '>' || c.is_whitespace())
        });
        if let Some(t) = raw {
            let open_end = rest.find('>').map(|p| p + 1).unwrap_or(rest.len());
            out.push_str(&html[i..i + open_end]);
            let close = format!("</{t}");
            let after = &lower[i + open_end..];
            match after.find(&close) {
                Some(p) => {
                    let tail = &lower[i + open_end + p..];
                    let gt = tail.find('>').map(|x| x + 1).unwrap_or(tail.len());
                    out.push_str(&format!("</{t}>"));
                    i += open_end + p + gt;
                }
                None => break,
            }
            continue;
        }
        let ch = html[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Every start tag in `html`, in document order, outside comments and script or style bodies.
pub fn parse_tags(html: &str) -> Vec<Tag> {
    let text = strip_opaque(html);
    let bytes = text.as_bytes();
    let mut tags = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' || i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < bytes.len()
            && !bytes[j].is_ascii_whitespace()
            && bytes[j] != b'>'
            && bytes[j] != b'/'
        {
            j += 1;
        }
        let name = text[i + 1..j].to_ascii_lowercase();
        let mut attrs = BTreeMap::new();
        loop {
            while j < bytes.len() && (bytes[j].is_ascii_whitespace() || bytes[j] == b'/') {
                j += 1;
            }
            if j >= bytes.len() || bytes[j] == b'>' {
                break;
            }
            let ks = j;
            while j < bytes.len()
                && !bytes[j].is_ascii_whitespace()
                && bytes[j] != b'='
                && bytes[j] != b'>'
                && bytes[j] != b'/'
            {
                j += 1;
            }
            let key = text[ks..j].to_ascii_lowercase();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let mut val = String::new();
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let q = bytes[j];
                    j += 1;
                    let vs = j;
                    while j < bytes.len() && bytes[j] != q {
                        j += 1;
                    }
                    val = text[vs..j.min(text.len())].to_string();
                    j += 1;
                } else {
                    let vs = j;
                    while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                        j += 1;
                    }
                    val = text[vs..j].to_string();
                }
            }
            if !key.is_empty() {
                attrs.insert(key, val);
            }
        }
        tags.push(Tag { name, attrs });
        i = j + 1;
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(html: &str) -> Vec<String> {
        parse_tags(html).into_iter().map(|t| t.name).collect()
    }

    #[test]
    fn reads_names_and_quoted_or_bare_attributes_in_lower_case() {
        let tags = parse_tags(r#"<DIV ID="a" data-start='1.5' data-x=bare CLASS>"#);
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "div");
        assert_eq!(tags[0].attrs["id"], "a");
        assert_eq!(tags[0].attrs["data-start"], "1.5");
        assert_eq!(tags[0].attrs["data-x"], "bare");
        assert_eq!(tags[0].attrs["class"], "");
    }

    #[test]
    fn a_tag_inside_a_comment_or_a_script_body_is_not_read() {
        let html = "<!-- <img src=a> --><script>var s = '<img src=b>';</script><p>";
        assert_eq!(names(html), vec!["script", "p"]);
    }

    #[test]
    fn a_script_keeps_its_src_attribute() {
        let tags = parse_tags(r#"<script src="lib/x.js"></script>"#);
        assert_eq!(tags[0].name, "script");
        assert_eq!(tags[0].attrs["src"], "lib/x.js");
    }

    #[test]
    fn an_unclosed_script_ends_the_scan_without_panicking() {
        assert_eq!(
            names("<div></div><script>var x = 1;"),
            vec!["div", "script"]
        );
    }

    #[test]
    fn multibyte_text_between_tags_does_not_break_the_scan() {
        assert_eq!(names("<p>héllo ✓</p><i>"), vec!["p", "i"]);
    }
}
