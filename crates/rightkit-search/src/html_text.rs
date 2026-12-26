//! HTML to indexable plain text. Only visible text survives: tags, attribute
//! values, comments and the contents of `<script>`, `<style>` and `<head>` are
//! dropped, entities are decoded and whitespace is collapsed. No dependency.

const SKIPPED_BLOCKS: [&str; 3] = ["script", "style", "head"];
const INLINE_TAGS: [&str; 14] = [
    "a", "b", "i", "u", "em", "strong", "span", "font", "small", "big", "sub", "sup", "code",
    "abbr",
];

/// Visible text of `html`, entities decoded and whitespace collapsed, for an FTS index.
pub fn html_to_text(html: &str) -> String {
    let b = html.as_bytes();
    let mut out = String::with_capacity(html.len() / 3);
    let (mut i, mut run) = (0usize, 0usize);
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(&next) = b.get(i + 1) else { break };
        if !(next.is_ascii_alphabetic() || next == b'/' || next == b'!' || next == b'?') {
            i += 1; // a literal '<' in text
            continue;
        }
        push_decoded(&mut out, &html[run..i]);
        if b[i + 1..].starts_with(b"!--") {
            i = find_ci(b, b"-->", i + 4).map_or(b.len(), |p| p + 3);
            out.push(' ');
            run = i;
            continue;
        }
        let closing = next == b'/';
        let name_start = i + 1 + usize::from(closing);
        let name_end = name_start
            + b[name_start.min(b.len())..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric())
                .count();
        let name = html[name_start.min(name_end)..name_end].to_ascii_lowercase();
        let tag_end = tag_end(b, name_end);
        i = tag_end;
        if !closing
            && SKIPPED_BLOCKS.contains(&name.as_str())
            && !(tag_end >= 2 && b[tag_end - 2] == b'/')
        {
            i = match find_tag(b, &format!("</{name}"), tag_end) {
                Some(p) => tag_end_from(b, p),
                // `</head>` is optional: the body ends the head. Without either, go on reading.
                None if name == "head" => find_tag(b, "<body", tag_end).unwrap_or(tag_end),
                None => b.len(),
            };
        }
        if !INLINE_TAGS.contains(&name.as_str()) {
            out.push(' ');
        }
        run = i;
    }
    if run < b.len() {
        push_decoded(&mut out, &html[run..]);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Index just past the `>` that ends the tag whose name ends at `from`,
/// ignoring any `>` inside a quoted attribute value.
fn tag_end(b: &[u8], from: usize) -> usize {
    let mut quote = 0u8;
    let mut opened_at = from;
    for (k, &c) in b.iter().enumerate().skip(from) {
        match (quote, c) {
            (0, b'"' | b'\'') if opens_value(b, k) => {
                quote = c;
                opened_at = k;
            }
            (q, c) if q != 0 && q == c => quote = 0,
            (0, b'>') => return k + 1,
            _ => {}
        }
    }
    // An unclosed value quote must not swallow the rest: the tag ends at the first `>` after it.
    if quote != 0 {
        return b[opened_at..]
            .iter()
            .position(|&c| c == b'>')
            .map_or(b.len(), |p| opened_at + p + 1);
    }
    b.len()
}

/// A quote only opens an attribute value when it follows `=`; a stray
/// apostrophe elsewhere in a tag must not swallow the rest of the message.
fn opens_value(b: &[u8], k: usize) -> bool {
    b[..k].iter().rev().find(|c| !c.is_ascii_whitespace()) == Some(&b'=')
}

fn tag_end_from(b: &[u8], at: usize) -> usize {
    tag_end(b, at + 2)
}

/// [`find_ci`] for a tag opening (`<body`, `</head`): a longer name (`</header`) is not it.
fn find_tag(hay: &[u8], tag: &str, mut from: usize) -> Option<usize> {
    loop {
        let at = find_ci(hay, tag.as_bytes(), from)?;
        if !hay
            .get(at + tag.len())
            .is_some_and(u8::is_ascii_alphanumeric)
        {
            return Some(at);
        }
        from = at + 1;
    }
}

fn find_ci(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() || needle.is_empty() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
        .map(|p| p + from)
}

/// `text` with its character references decoded (`&#39;` becomes an apostrophe). Tags and
/// whitespace are kept.
pub fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_decoded(&mut out, text);
    out
}

fn push_decoded(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        let after = &rest[p + 1..];
        let semi = after.as_bytes().iter().take(12).position(|&c| c == b';');
        if let Some(ch) = semi.and_then(|e| decode_entity(&after[..e]).map(|c| (c, e))) {
            out.push(ch.0);
            rest = &after[ch.1 + 1..];
            continue;
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
}

fn decode_entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_entities, html_to_text};

    #[test]
    fn decodes_entities_and_keeps_tags() {
        assert_eq!(decode_entities("it&#39;s <b>  &amp;"), "it's <b>  &");
    }

    #[test]
    fn keeps_visible_text_only() {
        let html = "<html><head><title>Hidden</title><style>.x{color:red}</style></head>\
            <body class=\"zebra\"><p style=\"a>b\">Hello <b>wor</b>ld</p>\
            <script>var secret = 1;</script><!-- note --><a href=\"http://e.test/q\">Pay&nbsp;now</a>\
            <br/>caf&#233; &amp; &lt;tea&gt; 1 < 2</body></html>";
        let t = html_to_text(html);
        assert_eq!(t, "Hello world Pay now café & <tea> 1 < 2");
    }

    #[test]
    fn a_head_without_its_end_tag_does_not_hide_the_body() {
        let html = "<html><head><title>T</title><body><p>Hello world</p></body></html>";
        assert_eq!(html_to_text(html), "Hello world");
        let html = "<head><meta charset=utf-8><body><header>Top</header><p>Rest</p>";
        assert_eq!(html_to_text(html), "Top Rest");
    }

    #[test]
    fn an_unclosed_attribute_quote_keeps_the_text_after_its_tag() {
        assert_eq!(html_to_text(r#"<a href="x>hello</a> world"#), "hello world");
    }

    #[test]
    fn tolerates_unterminated_markup() {
        assert_eq!(html_to_text("a <b"), "a");
        assert_eq!(html_to_text("x <script>never closed"), "x");
        assert_eq!(
            html_to_text("fish & chips &bogus; &#xZZ;"),
            "fish & chips &bogus; &#xZZ;"
        );
    }
}
