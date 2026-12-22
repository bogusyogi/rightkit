use super::*;

/// Gmail base64url (URL-safe, often unpadded). Normalize to standard + pad.
pub fn decode_b64url(data: &str) -> Vec<u8> {
    let mut s = data.replace('-', "+").replace('_', "/");
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, s.as_bytes())
        .unwrap_or_default()
}

/// The `raw` field Gmail's draft and send calls take: URL-safe base64 of the MIME text, padded
/// (the owner's `base64url_encode` is unpadded; Gmail's documented examples pad).
pub fn encode_raw(mime: &str) -> String {
    let mut raw = rightkit_crypto::base64url_encode(mime.as_bytes());
    while !raw.len().is_multiple_of(4) {
        raw.push('=');
    }
    raw
}

/// Header node from Gmail's MIME payload tree.
#[derive(Deserialize)]
pub struct Header {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
}

/// Body node from Gmail's MIME payload tree.
#[derive(Deserialize)]
pub struct PartBody {
    #[serde(rename = "attachmentId", default)]
    pub attachment_id: Option<String>,
    #[serde(default)]
    pub size: Option<i64>,
    #[serde(default)]
    pub data: String,
}

/// Recursive Gmail MIME payload part.
#[derive(Deserialize)]
pub struct Part {
    #[serde(rename = "mimeType", default)]
    pub mime_type: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub headers: Vec<Header>,
    pub body: Option<PartBody>,
    #[serde(default)]
    pub parts: Vec<Part>,
}

/// RFC 2047-encode a header value if it isn't plain ASCII (so non-ASCII subjects
/// / display names survive). ASCII passes through unchanged.
fn enc_header(s: &str) -> String {
    if s.is_ascii() {
        s.to_string()
    } else {
        format!(
            "=?UTF-8?B?{}?=",
            rightkit_crypto::base64_encode(s.as_bytes())
        )
    }
}

/// One outgoing attachment from the compose UI: the bytes already base64-encoded
/// in the webview (FileReader). camelCase to match the JS `SendReq.attachments`.
#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingAttachment {
    pub filename: String,
    pub mime_type: String,
    pub data_b64: String,
}

/// A random MIME multipart boundary unlikely to occur in any part.
fn mime_boundary() -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::fill(&mut b);
    format!("=_rightkit_{}", rightkit_fs::digest::hex(&b))
}

/// Re-wrap base64 to 76-char CRLF lines (RFC 2045), stripping any existing
/// whitespace the webview may have inserted.
fn wrap_b64(data: &str) -> String {
    let clean: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    let mut out = String::with_capacity(clean.len() + clean.len() / 76 + 2);
    let mut i = 0;
    let n = clean.len();
    while i < n {
        let end = (i + 76).min(n);
        out.push_str(&clean[i..end]);
        out.push_str("\r\n");
        i = end;
    }
    out
}

/// Strip control characters, quote and backslash from a filename so it can't
/// inject MIME headers or break out of the quoted string.
fn header_safe_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c == '"' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// Normalize a recipient-list header value: split on commas, trim each entry,
/// drop empties. The compose autocomplete appends a trailing ", " after each
/// pick, which otherwise leaves a dangling address Gmail rejects as an
/// "Invalid Bcc/Cc header" (HTTP 400). Returns "" when nothing valid remains.
fn clean_addrs(s: &str) -> String {
    s.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A header value with every control character (CR and LF included) turned into a space, so no
/// value can start a header of its own.
fn header_value(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Whether `entry` (`addr@host.tld` or `Name <addr@host.tld>`) holds a usable address.
fn has_address(entry: &str) -> bool {
    let addr = match (entry.rfind('<'), entry.strip_suffix('>')) {
        (Some(open), Some(inner)) => inner.get(open + 1..).unwrap_or_default(),
        _ => entry,
    };
    let Some((local, domain)) = addr.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && !addr.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '<' | '>' | '(' | ')' | ',' | ';' | ':' | '"' | '\\' | '[' | ']'
                )
        })
}

/// The first entry of a recipient list that holds no usable address. A comma inside a quoted
/// name or angle brackets does not split entries.
pub fn invalid_recipient(list: &str) -> Option<&str> {
    let (mut quoted, mut angle, mut escaped) = (false, false, false);
    let bad = list
        .split(|c: char| {
            if escaped {
                escaped = false;
                return false;
            }
            match c {
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                '<' if !quoted => angle = true,
                '>' if !quoted => angle = false,
                ',' => return !quoted && !angle,
                _ => {}
            }
            false
        })
        .map(str::trim)
        .find(|entry| !entry.is_empty() && !has_address(entry));
    bad
}

/// The byte length of the tag at the start of `s`, quoted `>` characters included.
fn tag_len(s: &str) -> usize {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return i + 1,
            None => {}
        }
    }
    s.len()
}

/// An image the HTML body carried as a `data:` URL, moved to a part of its own.
struct InlineImage {
    cid: String,
    mime_type: String,
    data_b64: String,
}

/// Rewrite every `<img src="data:image/…;base64,…">` of an HTML body to a `cid:` reference and
/// return the images, to be sent as `multipart/related` parts.
fn extract_inline_images(body: &str) -> (String, Vec<InlineImage>) {
    const SRC: &str = " src=\"data:image/";
    let mut out = String::with_capacity(body.len());
    let mut images = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<img") {
        let (before, from_tag) = rest.split_at(start);
        out.push_str(before);
        let (tag, after) = from_tag.split_at(tag_len(from_tag));
        rest = after;
        let parsed = tag.find(SRC).and_then(|at| {
            let value_at = at + " src=\"".len();
            let value = tag.get(value_at..)?;
            let value = value.get(..value.find('"')?)?;
            let (mime_type, data_b64) = value.strip_prefix("data:")?.split_once(";base64,")?;
            Some((value_at, value.len(), mime_type, data_b64))
        });
        let Some((value_at, value_len, mime_type, data_b64)) = parsed else {
            out.push_str(tag);
            continue;
        };
        let mut id = [0u8; 12];
        let _ = getrandom::fill(&mut id);
        let cid = format!("{}@inline", rightkit_fs::digest::hex(&id));
        out.push_str(tag.get(..value_at).unwrap_or_default());
        out.push_str("cid:");
        out.push_str(&cid);
        out.push_str(tag.get(value_at + value_len..).unwrap_or_default());
        images.push(InlineImage {
            cid,
            mime_type: header_value(mime_type),
            data_b64: data_b64.to_string(),
        });
    }
    out.push_str(rest);
    (out, images)
}

/// The body with its own headers: one text part, or `multipart/related` when the HTML carries
/// inline images.
fn body_part(body: &str, is_html: bool) -> String {
    let ctype = if is_html { "text/html" } else { "text/plain" };
    let text_headers = format!(
        "Content-Type: {ctype}; charset=\"UTF-8\"\r\nContent-Transfer-Encoding: 8bit\r\n\r\n"
    );
    let (html, images) = if is_html {
        extract_inline_images(body)
    } else {
        (body.to_string(), Vec::new())
    };
    if images.is_empty() {
        return format!("{text_headers}{html}");
    }
    let boundary = mime_boundary();
    let mut out = format!(
        "Content-Type: multipart/related; boundary=\"{boundary}\"; type=\"{ctype}\"\r\n\r\n\
         --{boundary}\r\n{text_headers}{html}\r\n"
    );
    for image in &images {
        out.push_str(&format!(
            "--{boundary}\r\nContent-Type: {}\r\nContent-Transfer-Encoding: base64\r\n\
             Content-ID: <{}>\r\nContent-Disposition: inline\r\n\r\n",
            image.mime_type, image.cid
        ));
        out.push_str(&wrap_b64(&image.data_b64));
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    out
}

/// Build an RFC 822 message. With no attachments it's a single `text/html`
/// (when `is_html`) or `text/plain` part; with attachments it's `multipart/mixed`
/// (body part + base64 attachment parts). The body is sent verbatim (HTML bodies
/// are DOMPurify-sanitized in the webview first). Bcc is included so Gmail
/// delivers to those recipients; Gmail strips the Bcc header from the copy.
/// `in_reply_to` (the original Message-ID, or the whole reference chain oldest first with the
/// parent last, space separated) threads replies for other clients. No header value can carry a
/// line break. Images in an HTML body given as `data:` URLs are sent as `cid:` parts.
#[allow(clippy::too_many_arguments)] // one argument per API field, as the host's call sites pass them
pub fn build_raw_mime(
    from: &str,
    to: &str,
    cc: &str,
    bcc: &str,
    subject: &str,
    body: &str,
    is_html: bool,
    in_reply_to: Option<&str>,
    attachments: &[OutgoingAttachment],
) -> String {
    let to_c = header_value(&clean_addrs(to));
    let cc_c = header_value(&clean_addrs(cc));
    let bcc_c = header_value(&clean_addrs(bcc));
    let mut h = String::new();
    h.push_str(&format!("From: {}\r\n", header_value(from)));
    if !to_c.is_empty() {
        h.push_str(&format!("To: {to_c}\r\n"));
    }
    if !cc_c.is_empty() {
        h.push_str(&format!("Cc: {cc_c}\r\n"));
    }
    if !bcc_c.is_empty() {
        h.push_str(&format!("Bcc: {bcc_c}\r\n"));
    }
    h.push_str(&format!(
        "Subject: {}\r\n",
        enc_header(&header_value(subject))
    ));
    let chain = header_value(in_reply_to.unwrap_or_default());
    let references: Vec<&str> = chain.split_whitespace().collect();
    if let Some(parent) = references.last() {
        h.push_str(&format!("In-Reply-To: {parent}\r\n"));
        h.push_str(&format!("References: {}\r\n", references.join("\r\n ")));
    }
    h.push_str("MIME-Version: 1.0\r\n");

    if attachments.is_empty() {
        h.push_str(&body_part(body, is_html));
        return h;
    }

    let boundary = mime_boundary();
    h.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n"
    ));
    // Body part.
    h.push_str(&format!("--{boundary}\r\n"));
    h.push_str(&body_part(body, is_html));
    h.push_str("\r\n");
    // Attachment parts.
    for a in attachments {
        let mime = header_value(&a.mime_type);
        let mime = if mime.is_empty() {
            "application/octet-stream"
        } else {
            mime.as_str()
        };
        let fname = header_safe_filename(&a.filename);
        h.push_str(&format!("--{boundary}\r\n"));
        h.push_str(&format!("Content-Type: {mime}; name=\"{fname}\"\r\n"));
        h.push_str("Content-Transfer-Encoding: base64\r\n");
        h.push_str(&format!(
            "Content-Disposition: attachment; filename=\"{fname}\"\r\n\r\n"
        ));
        h.push_str(&wrap_b64(&a.data_b64));
    }
    h.push_str(&format!("--{boundary}--\r\n"));
    h
}
