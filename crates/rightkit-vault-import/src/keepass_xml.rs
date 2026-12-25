//! KeePass 2.x "KeePass XML" export (File > Export > KeePass XML (2.x) in KeePass, KeePassXC and compatible apps).
//!
//! A `.kdbx` database itself is not read (`Error::Unsupported`): see the README. The XML is read by a small
//! tokenizer written for this crate (no DTD, no external entities, bounded depth and size) and streamed group by
//! group; one entry at a time is built into a small tree, mapped, and dropped (its secret text zeroed).

use std::cell::Cell;

use rightkit_password_vault::ItemKind;
use zeroize::Zeroizing;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};

const MAX_DEPTH: usize = 32;
const MAX_NODES_PER_ENTRY: usize = 50_000;
const KDBX_MAGIC: [u8; 4] = [0x03, 0xD9, 0xA2, 0x9A];

enum Ev {
    Open {
        name: String,
        protected: bool,
        empty: bool,
    },
    Close(String),
    Text(Zeroizing<String>),
}

struct Lexer<'a> {
    text: &'a str,
    b: &'a [u8],
    i: usize,
    max_field: usize,
    /// The position newlines are counted up to, and how many there are before it.
    counted: Cell<(usize, usize)>,
}

impl<'a> Lexer<'a> {
    /// The line of the current position. Only the bytes since the last call are counted, so asking for every
    /// entry stays linear in the file.
    fn line(&self) -> usize {
        let end = self.i.min(self.b.len());
        let (mut at, mut newlines) = self.counted.get();
        if at > end {
            (at, newlines) = (0, 0);
        }
        newlines += self
            .b
            .get(at..end)
            .map(|s| s.iter().filter(|c| **c == b'\n').count())
            .unwrap_or(0);
        self.counted.set((end, newlines));
        1 + newlines
    }

    fn fail<T>(&self, reason: &str) -> Result<T> {
        Err(Error::format(format!("line {}", self.line()), reason))
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.i..).unwrap_or("")
    }

    fn find_from(&self, from: usize, pat: &str) -> Option<usize> {
        self.text
            .get(from..)
            .and_then(|s| s.find(pat))
            .map(|p| from + p)
    }

    fn unescape(&self, raw: &str) -> Result<String> {
        if !raw.contains('&') {
            return Ok(raw.to_string());
        }
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(at) = rest.find('&') {
            out.push_str(rest.get(..at).unwrap_or(""));
            let after = rest.get(at + 1..).unwrap_or("");
            let Some(semi) = after.find(';') else {
                return self.fail("an entity reference is not closed");
            };
            let name = after.get(..semi).unwrap_or("");
            match name {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ => {
                    let code = if let Some(hex) =
                        name.strip_prefix("#x").or_else(|| name.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else if let Some(dec) = name.strip_prefix('#') {
                        dec.parse::<u32>().ok()
                    } else {
                        None
                    };
                    match code.and_then(char::from_u32) {
                        Some(ch) if ch != '\0' => out.push(ch),
                        _ => return self.fail("an unknown or invalid entity reference"),
                    }
                }
            }
            rest = after.get(semi + 1..).unwrap_or("");
        }
        out.push_str(rest);
        Ok(out)
    }

    fn next(&mut self) -> Result<Option<Ev>> {
        loop {
            if self.i >= self.b.len() {
                return Ok(None);
            }
            let rest = self.rest();
            if rest.starts_with("<?") {
                match self.find_from(self.i, "?>") {
                    Some(e) => {
                        self.i = e + 2;
                        continue;
                    }
                    None => return self.fail("a processing instruction is not closed"),
                }
            }
            if rest.starts_with("<!--") {
                match self.find_from(self.i + 4, "-->") {
                    Some(e) => {
                        self.i = e + 3;
                        continue;
                    }
                    None => return self.fail("a comment is not closed"),
                }
            }
            if rest.starts_with("<![CDATA[") {
                let start = self.i + 9;
                return match self.find_from(start, "]]>") {
                    Some(end) => {
                        let content = self.text.get(start..end).unwrap_or("").to_string();
                        self.i = end + 3;
                        Ok(Some(Ev::Text(Zeroizing::new(content))))
                    }
                    None => self.fail("a CDATA section is not closed"),
                };
            }
            if rest.starts_with("<!") {
                return self.fail("a DOCTYPE or declaration is not allowed");
            }
            if rest.starts_with("</") {
                let Some(end) = self.find_from(self.i, ">") else {
                    return self.fail("a closing tag is not closed");
                };
                let name = self
                    .text
                    .get(self.i + 2..end)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                self.i = end + 1;
                return Ok(Some(Ev::Close(name)));
            }
            if rest.starts_with('<') {
                return self.open_tag().map(Some);
            }
            let end = self.find_from(self.i, "<").unwrap_or(self.b.len());
            let raw = self.text.get(self.i..end).unwrap_or("");
            if raw.len() > self.max_field {
                return self.fail("a text value is longer than the field limit");
            }
            let decoded = self.unescape(raw)?;
            self.i = end;
            return Ok(Some(Ev::Text(Zeroizing::new(decoded))));
        }
    }

    fn open_tag(&mut self) -> Result<Ev> {
        let start = self.i + 1;
        let mut j = start;
        let mut quote: Option<u8> = None;
        loop {
            match self.b.get(j) {
                None => return self.fail("a tag is not closed"),
                Some(&c) => {
                    match quote {
                        Some(q) => {
                            if c == q {
                                quote = None;
                            }
                        }
                        None => {
                            if c == b'"' || c == b'\'' {
                                quote = Some(c);
                            } else if c == b'>' {
                                break;
                            }
                        }
                    }
                    j += 1;
                }
            }
        }
        let inner = self.text.get(start..j).unwrap_or("");
        let (inner, empty) = match inner.strip_suffix('/') {
            Some(x) => (x, true),
            None => (inner, false),
        };
        let name_end = inner
            .find(|c: char| c.is_whitespace())
            .unwrap_or(inner.len());
        let name = inner.get(..name_end).unwrap_or("").to_string();
        if name.is_empty() {
            return self.fail("a tag has no name");
        }
        let attrs = inner.get(name_end..).unwrap_or("");
        if attribute_is_true(attrs, "Protected") {
            return self.fail(
                "this XML holds inner-protected (encrypted) values; export `KeePass XML (2.x)` from the application instead",
            );
        }
        // `ProtectInMemory` is the flag an exported value carries: it marks a field the owner treats as secret.
        let protected = attribute_is_true(attrs, "ProtectInMemory");
        self.i = j + 1;
        Ok(Ev::Open {
            name,
            protected,
            empty,
        })
    }
}

/// True when `attrs` holds `key="true"` (case-insensitive), the only attribute this importer reads.
fn attribute_is_true(attrs: &str, key: &str) -> bool {
    let mut rest = attrs.trim();
    while let Some(eq) = rest.find('=') {
        let name = rest.get(..eq).unwrap_or("").trim();
        let after = rest.get(eq + 1..).unwrap_or("").trim_start();
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            return false;
        };
        let body = after.get(1..).unwrap_or("");
        let Some(close) = body.find(quote) else {
            return false;
        };
        let value = body.get(..close).unwrap_or("");
        if name.eq_ignore_ascii_case(key) && value.eq_ignore_ascii_case("true") {
            return true;
        }
        rest = body.get(close + 1..).unwrap_or("").trim_start();
    }
    false
}

struct Node {
    name: String,
    protected: bool,
    text: Zeroizing<String>,
    children: Vec<Node>,
}

fn subtree(
    lex: &mut Lexer<'_>,
    name: String,
    protected: bool,
    empty: bool,
    depth: usize,
    budget: &mut usize,
) -> Result<Node> {
    if depth > MAX_DEPTH {
        return lex.fail("elements are nested too deeply");
    }
    if *budget == 0 {
        return lex.fail("an entry holds too many elements");
    }
    *budget -= 1;
    let mut node = Node {
        name,
        protected,
        text: Zeroizing::new(String::new()),
        children: Vec::new(),
    };
    if empty {
        return Ok(node);
    }
    loop {
        match lex.next()? {
            None => return lex.fail("the file ends inside an element"),
            Some(Ev::Text(t)) => {
                if node.text.is_empty() {
                    node.text = t;
                } else {
                    node.text.push_str(&t);
                }
            }
            Some(Ev::Close(n)) => {
                if n != node.name {
                    return lex.fail("a closing tag does not match its opening tag");
                }
                return Ok(node);
            }
            Some(Ev::Open {
                name,
                protected,
                empty,
            }) => {
                let child = subtree(lex, name, protected, empty, depth + 1, budget)?;
                node.children.push(child);
            }
        }
    }
}

fn child<'n>(node: &'n Node, name: &str) -> Option<&'n Node> {
    node.children.iter().find(|c| c.name == name)
}

fn shown(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_graphic())
        .take(40)
        .collect()
}

struct GroupCtx {
    name: String,
    uuid: String,
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    if bytes.starts_with(&KDBX_MAGIC) {
        return Err(Error::Unsupported(
            "a .kdbx database is encrypted and is not read; in KeePass use File > Export > KeePass XML (2.x), or in KeePassXC Database > Export to XML, and import that",
        ));
    }
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => {
            let upto = bytes.get(..e.valid_up_to()).unwrap_or(&[]);
            let line = 1 + upto.iter().filter(|b| **b == b'\n').count();
            return Err(Error::format(
                format!("line {line}"),
                "the file is not UTF-8 text",
            ));
        }
    };
    let mut lex = Lexer {
        text,
        b: text.as_bytes(),
        i: 0,
        max_field: limits.max_field_len,
        counted: Cell::new((0, 0)),
    };
    let mut c = Collector::new(SourceFormat::KeePassXml, *limits);
    let mut stack: Vec<String> = Vec::new();
    let mut groups: Vec<GroupCtx> = Vec::new();
    let mut recycle = String::new();
    let mut saw_root = false;
    let mut entries = 0usize;

    while let Some(ev) = lex.next()? {
        match ev {
            Ev::Text(_) => {}
            Ev::Close(name) => match stack.pop() {
                Some(open) if open == name => {
                    if open == "Group" {
                        groups.pop();
                    }
                }
                _ => return lex.fail("a closing tag does not match its opening tag"),
            },
            Ev::Open {
                name,
                protected,
                empty,
            } => {
                let parent = stack.last().cloned().unwrap_or_default();
                let tag = name.clone();
                match (parent.as_str(), tag.as_str()) {
                    ("", "KeePassFile") => {
                        saw_root = true;
                        if !empty {
                            stack.push(name);
                        }
                    }
                    (_, "Entry") => {
                        entries += 1;
                        if entries > limits.max_items {
                            return Err(Error::TooManyItems {
                                limit: limits.max_items,
                                at: format!("line {}", lex.line()),
                            });
                        }
                        let line = lex.line();
                        let mut budget = MAX_NODES_PER_ENTRY;
                        let node = subtree(&mut lex, name, protected, empty, 0, &mut budget)?;
                        let in_bin =
                            !recycle.is_empty() && groups.iter().any(|g| g.uuid == recycle);
                        let path: Vec<&str> =
                            groups.iter().skip(1).map(|g| g.name.as_str()).collect();
                        let folder = if path.is_empty() {
                            None
                        } else {
                            Some(path.join("/"))
                        };
                        let record = format!("entry {entries} (line {line})");
                        entry(&mut c, &node, &record, folder, in_bin)?;
                    }
                    (_, "Group") => {
                        if !empty {
                            groups.push(GroupCtx {
                                name: String::new(),
                                uuid: String::new(),
                            });
                            stack.push(name);
                        }
                    }
                    ("Group", "Name") | ("Group", "UUID") | ("Group", "Notes") => {
                        let mut budget = 8usize;
                        let node = subtree(&mut lex, name, protected, empty, 0, &mut budget)?;
                        if let Some(g) = groups.last_mut() {
                            match node.name.as_str() {
                                "Name" => g.name = node.text.trim().to_string(),
                                "UUID" => g.uuid = node.text.trim().to_string(),
                                _ => {
                                    if !node.text.trim().is_empty() {
                                        c.note(format!(
                                            "the notes of group `{}` are not read",
                                            g.name.chars().take(60).collect::<String>()
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    ("Meta", "RecycleBinUUID") => {
                        let mut budget = 8usize;
                        let node = subtree(&mut lex, name, protected, empty, 0, &mut budget)?;
                        recycle = node.text.trim().to_string();
                    }
                    ("KeePassFile", "Meta") => {
                        c.note("KeePass Meta (database name, custom icons, history settings, memory protection) is not read.");
                        if !empty {
                            stack.push(name);
                        }
                    }
                    ("KeePassFile", "Root") => {
                        if !empty {
                            stack.push(name);
                        }
                    }
                    ("KeePassFile", other) | ("Root", other) => {
                        c.note(format!(
                            "element `{}` under {} is not read",
                            shown(other),
                            shown(&parent)
                        ));
                        if !empty {
                            stack.push(name);
                        }
                    }
                    _ => {
                        if !empty {
                            stack.push(name);
                        }
                    }
                }
            }
        }
    }
    if !stack.is_empty() {
        return lex.fail("the file ends inside an element");
    }
    if !saw_root {
        return Err(Error::format(
            "line 1",
            "no KeePassFile element: this is not a KeePass 2.x XML export",
        ));
    }
    c.note("KeePass group settings (icons, expansion state, auto-type defaults, times) and entry presentation (icon, colours) are not stored.");
    c.note("KeePass has no passkey item: passkeys kept in KeePassXC entries are not exported to XML and must be registered again.");
    Ok(c.finish())
}

fn entry(
    c: &mut Collector,
    node: &Node,
    record: &str,
    folder: Option<String>,
    in_bin: bool,
) -> Result<()> {
    let mut title = String::new();
    for s in node.children.iter().filter(|n| n.name == "String") {
        if let (Some(k), Some(v)) = (child(s, "Key"), child(s, "Value")) {
            if k.text.as_str() == "Title" {
                title = v.text.to_string();
            }
        }
    }
    let mut work = Work::new(record, &title, ItemKind::Login);
    work.folder = folder;
    if in_bin {
        work.flag("deleted_in_source");
        work.field("deleted_in_source", "true");
    }
    for n in &node.children {
        match n.name.as_str() {
            "String" => {
                let (Some(k), Some(v)) = (child(n, "Key"), child(n, "Value")) else {
                    work.unmapped("String (without a Key and a Value)");
                    continue;
                };
                let key = k.text.trim();
                let value = v.text.as_str();
                match key {
                    "Title" => {}
                    "UserName" => work.username = Some(value.to_string()),
                    "Password" => work.secret("password", value),
                    "URL" => work.url(value),
                    "Notes" => work.secret("note", value),
                    "otp" | "TimeOtp-Secret-Base32" => {
                        if work.secrets.contains_key("totp_seed") {
                            work.custom_secret(key, value);
                        } else {
                            work.secret("totp_seed", value);
                        }
                    }
                    other => {
                        // The seeds of the KeeTrayTOTP plugin and of KeePass are secrets, protected or not.
                        if v.protected
                            || other == "TOTP Seed"
                            || other.starts_with("TimeOtp-Secret")
                            || other.starts_with("HmacOtp-Secret")
                        {
                            work.custom_secret(other, value);
                        } else {
                            work.custom_field(other, value);
                        }
                    }
                }
                for extra in v.children.iter() {
                    work.unmapped(format!(
                        "String `{}` child `{}`",
                        shown(key),
                        shown(&extra.name)
                    ));
                }
            }
            "UUID" => work.field("source_id", n.text.trim()),
            "Tags" => work.field("tags", n.text.trim()),
            "Times" => {
                let mut other_data = false;
                for t in &n.children {
                    match t.name.as_str() {
                        "CreationTime" => work.field("source_created", t.text.trim()),
                        "LastModificationTime" => work.field("source_updated", t.text.trim()),
                        _ => {
                            if !t.text.trim().is_empty() {
                                other_data = true;
                            }
                        }
                    }
                }
                if other_data {
                    work.unmapped("Times (access, usage and expiry data)");
                }
            }
            "Binary" => {
                let key = child(n, "Key")
                    .map(|k| shown(k.text.trim()))
                    .unwrap_or_default();
                work.unmapped(format!("attachment `{key}`"));
            }
            "History" => {
                let earlier = n.children.iter().filter(|e| e.name == "Entry").count();
                if earlier > 0 {
                    work.unmapped(format!(
                        "History ({earlier} earlier versions, not imported)"
                    ));
                }
            }
            "AutoType" => {
                if !n.children.is_empty() {
                    work.unmapped("AutoType");
                }
            }
            "IconID" | "CustomIconUUID" | "ForegroundColor" | "BackgroundColor"
            | "QualityCheck" => {}
            "OverrideURL" => {
                if !n.text.trim().is_empty() {
                    work.unmapped("OverrideURL");
                }
            }
            other => {
                if !n.text.trim().is_empty() || !n.children.is_empty() {
                    work.unmapped(shown(other));
                }
            }
        }
    }
    // KeePass writes the UserName element of an entry even when it is blank.
    let has_login_data = work
        .username
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty())
        || !work.urls.iter().all(|u| u.trim().is_empty())
        || work.secrets.contains_key("password")
        || work.secrets.contains_key("totp_seed");
    if !has_login_data && work.secrets.contains_key("note") {
        work.kind = ItemKind::Note;
    }
    if work.title.trim().is_empty() {
        return c.reject("login", source_ref(record, ""), "the entry has no Title");
    }
    c.accept(work)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<KeePassFile><Root><Group><Name>Root</Name><Entry>
<UUID>AAAA</UUID>
<String><Key>Title</Key><Value>Example</Value></String>
<String><Key>UserName</Key><Value>ada</Value></String>
<String><Key>Password</Key><Value ProtectInMemory="True">pw-one-7</Value></String>
<String><Key>URL</Key><Value>https://example.com</Value></String>
<String><Key>Recovery</Key><Value ProtectInMemory="True">code-42</Value></String>
<String><Key>Hint</Key><Value>first pet</Value></String>
<History>
<Entry><String><Key>Title</Key><Value>Example</Value></String></Entry>
<Entry><String><Key>Title</Key><Value>Example</Value></String></Entry>
</History>
</Entry></Group></Root></KeePassFile>"#;

    #[test]
    fn history_is_counted_and_protected_custom_fields_stay_secret() -> Result<()> {
        let batch = import(XML.as_bytes(), &Limits::default())?;
        assert_eq!(batch.items.len(), 1);
        let item = &batch.items[0];
        assert_eq!(
            item.secrets.get("custom.Recovery").map(|s| s.expose()),
            Some("code-42")
        );
        assert_eq!(
            item.fields.get("custom.Hint").map(String::as_str),
            Some("first pet")
        );
        assert!(!item.fields.contains_key("custom.Recovery"));
        assert!(batch.report.unmapped.iter().any(|u| u
            .fields
            .iter()
            .any(|f| f == "History (2 earlier versions, not imported)")));
        Ok(())
    }

    #[test]
    fn an_unprotected_one_time_code_seed_stays_secret() -> Result<()> {
        let xml = r#"<KeePassFile><Root><Group><Name>Root</Name><Entry>
<String><Key>Title</Key><Value>Example</Value></String>
<String><Key>TOTP Seed</Key><Value>JBSWY3DPEHPK3PXP</Value></String>
<String><Key>TimeOtp-Secret</Key><Value>made-up-seed</Value></String>
<String><Key>HmacOtp-Secret-Base32</Key><Value>made-up-counter-seed</Value></String>
</Entry></Group></Root></KeePassFile>"#;
        let batch = import(xml.as_bytes(), &Limits::default())?;
        for (name, value) in [
            ("custom.TOTP Seed", "JBSWY3DPEHPK3PXP"),
            ("custom.TimeOtp-Secret", "made-up-seed"),
            ("custom.HmacOtp-Secret-Base32", "made-up-counter-seed"),
        ] {
            let kept = batch.items[0].secrets.get(name).map(|s| s.expose());
            assert_eq!(kept, Some(value), "{name}");
            assert!(!batch.items[0].fields.contains_key(name));
        }
        Ok(())
    }

    #[test]
    fn an_entry_with_only_notes_and_blank_login_elements_is_a_note() -> Result<()> {
        let xml = r#"<KeePassFile><Root><Group><Name>Root</Name><Entry>
<String><Key>Title</Key><Value>Made up</Value></String>
<String><Key>UserName</Key><Value/></String>
<String><Key>Password</Key><Value ProtectInMemory="True"/></String>
<String><Key>URL</Key><Value></Value></String>
<String><Key>Notes</Key><Value>made-up words</Value></String>
</Entry></Group></Root></KeePassFile>"#;
        let batch = import(xml.as_bytes(), &Limits::default())?;
        assert_eq!(batch.items[0].kind, ItemKind::Note);
        assert!(batch.report.flagged.is_empty());
        Ok(())
    }

    #[test]
    fn every_entry_is_named_with_the_line_it_starts_on() -> Result<()> {
        let entry = "<Entry>\n<String><Key>Title</Key><Value>T</Value></String>\n<String><Key>UserName</Key><Value>u</Value></String>\n</Entry>\n";
        let other = entry.replace(">u<", ">v<");
        let xml = format!(
            "<KeePassFile><Root><Group>\n{entry}{other}\n\n{entry}</Group></Root></KeePassFile>"
        );
        let batch = import(xml.as_bytes(), &Limits::default())?;
        let records: Vec<&str> = batch
            .items
            .iter()
            .map(|i| i.source.record.as_str())
            .collect();
        // The third entry is an exact copy of the first and folds into it.
        assert_eq!(records, ["entry 1 (line 2)", "entry 2 (line 6)"]);
        assert_eq!(
            batch.report.duplicates[0].items[1].record,
            "entry 3 (line 12)"
        );
        Ok(())
    }

    #[test]
    fn a_kdbx_database_is_refused_as_unsupported() -> Result<()> {
        let kdbx = [0x03, 0xD9, 0xA2, 0x9A, 0x00, 0x00, 0x00, 0x00];
        assert!(matches!(
            import(&kdbx, &Limits::default()),
            Err(Error::Unsupported(_))
        ));
        Ok(())
    }
}
