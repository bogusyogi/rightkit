//! Hard exposure rules, applied before any allowlist or admission hook and not
//! overridable by configuration.
//!
//! Two layers:
//!
//! * **Universal** ([`forbidden`]): the system pasteboard is never agent-facing, for every app
//!   and every caller. Pasting or reading the clipboard crosses into other apps' data.
//! * **Dictation** ([`forbidden_with`] with `dictation = true`): HeardRight's rules
//!   (DESKTOP_PASTE_AND_MEDIA_SPEC; `rightkit-automation` LOCKED_RULES). Dictation control, text
//!   delivery into other apps and transcript history are never agent-facing *for an app that
//!   declares itself a dictation app* ([`crate::AppProfile::dictation`]). Other apps keep their
//!   own `history` or `delivery` commands; those words mean something else there.
//!
//! Names are matched by word, not by raw substring: `snake_case`, `kebab-case`, dotted, colon
//! and camelCase / PascalCase names all split into the same lowercase tokens, so
//! `pasteText`, `StartDictation` and `recentTranscripts` are refused exactly like
//! `paste_text`, `start_dictation` and `recent_transcripts`.
//!
//! `sensitive` apps additionally lose every generic read channel (`eval`, `dom`, `ax`,
//! `screenshot`), because those could read the same data back out of the webview.

use crate::spec::{
    Ask, Caller, Consequence, Effect, RunProfile, Surface, TargetDevice, ToolError, ToolSpec,
    ERR_NOT_ALLOWED, ERR_NOT_EXPOSED, ERR_UNKNOWN_TOOL,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Name tokens that are never exposed, for any app.
pub const FORBIDDEN_TOKENS: &[&str] = &["paste", "pasting", "pasteboard", "clipboard"];

/// Name tokens that are never exposed for a dictation app.
pub const DICTATION_TOKENS: &[&str] = &[
    "dictation",
    "dictate",
    "dictating",
    "history",
    "transcripts",
    "deliver",
    "delivery",
    "detokenize",
    "detokenization",
    "ptt",
];

/// Multi-word names that are never exposed for a dictation app (words split on any
/// non-alphanumeric).
pub const DICTATION_PHRASES: &[&[&str]] = &[
    &["recent", "transcript"],
    &["last", "transcript"],
    &["start", "capture"],
    &["stop", "capture"],
    &["push", "to", "talk"],
];

/// Compact (separator-free, lowercase) substrings that are refused wherever they appear, so a
/// name with no separator or case boundary (`getclipboardtext`) cannot slip past the token
/// split. Only words with no ordinary use inside another word.
const FORBIDDEN_COMPACT: &[&str] = &["pasteboard", "clipboard"];

/// Split `name` into lowercase word tokens: on every non-ASCII-alphanumeric character, and
/// inside a run on camelCase / PascalCase boundaries (`pasteText`, `StartDictation`), on
/// acronym ends (`PTTStart` -> `ptt`, `start`) and on letter/digit changes (`paste2text`).
/// `snake_case`, `kebab-case`, `dotted.names` and `colon:subjects` split as before.
fn tokens(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for run in name.split(|c: char| !c.is_ascii_alphanumeric()) {
        let chars: Vec<char> = run.chars().collect();
        let mut cur = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if i > 0 {
                let prev = chars[i - 1];
                let next = chars.get(i + 1).copied();
                let boundary = (prev.is_ascii_lowercase() && c.is_ascii_uppercase())
                    || (prev.is_ascii_digit() != c.is_ascii_digit())
                    || (prev.is_ascii_uppercase()
                        && c.is_ascii_uppercase()
                        && next.is_some_and(|n| n.is_ascii_lowercase()));
                if boundary && !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            cur.push(c.to_ascii_lowercase());
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

fn compact(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `Some(reason)` when `name` (a tool name, or an app command name) is never exposed for any
/// app (the universal layer only).
pub fn forbidden(name: &str) -> Option<String> {
    forbidden_with(name, false)
}

/// `Some(reason)` when `name` is never exposed: the universal layer, plus the dictation layer
/// when `dictation` is set.
pub fn forbidden_with(name: &str, dictation: bool) -> Option<String> {
    let toks = tokens(name);
    let compact = compact(name);
    for w in FORBIDDEN_COMPACT {
        if compact.contains(w) {
            return Some(format!(
                "`{w}` is never exposed to agents (no paste or pasteboard)"
            ));
        }
    }
    for t in &toks {
        if FORBIDDEN_TOKENS.contains(&t.as_str()) {
            return Some(format!(
                "`{t}` is never exposed to agents (no paste or pasteboard)"
            ));
        }
        if dictation && DICTATION_TOKENS.contains(&t.as_str()) {
            return Some(format!(
                "`{t}` is never exposed to agents for a dictation app (no dictation, delivery or history)"
            ));
        }
    }
    if dictation {
        for p in DICTATION_PHRASES {
            let hit = toks.windows(p.len()).any(|w| {
                w.iter()
                    .zip(p.iter())
                    .all(|(a, b)| a.trim_end_matches('s') == *b)
            });
            if hit {
                return Some(format!(
                    "`{}` is never exposed to agents (dictation rule)",
                    p.join("_")
                ));
            }
        }
    }
    None
}

/// Refuse `args` when any object in it, at any depth and inside arrays, has a key in `fields`
/// (matched exactly, as a JSON reader matches it). For arguments a host forwards to its engine,
/// where `fields` are the ones that carry authority an agent does not hold (an approval token, a
/// spending-limit override). The refusal is [`ERR_NOT_ALLOWED`] and names the field's path, never
/// its value. Parse arguments that arrive as JSON text first: a string is not looked inside.
pub fn refuse_fields(args: &Value, fields: &[&str]) -> Result<(), ToolError> {
    // Containers only, each linked to its parent, so memory does not grow with key length times
    // item count; a path is written once, on refusal. A queue, not recursion: the depth is the
    // caller's. Breadth first, so the shallowest field is reported.
    let mut queue: Vec<(Option<(usize, Step)>, &Value)> = vec![(None, args)];
    let mut next = 0;
    while let Some(&(_, value)) = queue.get(next) {
        match value {
            Value::Object(map) => {
                for (key, inner) in map {
                    if fields.contains(&key.as_str()) {
                        let mut steps = vec![Step::Key(key)];
                        let mut at = next;
                        while let Some((parent, step)) = queue[at].0 {
                            steps.push(step);
                            at = parent;
                        }
                        return Err(ToolError::new(
                            ERR_NOT_ALLOWED,
                            format!("`{}` is not accepted from an agent", path_of(&steps)),
                        ));
                    }
                    if inner.is_object() || inner.is_array() {
                        queue.push((Some((next, Step::Key(key))), inner));
                    }
                }
            }
            Value::Array(items) => queue.extend(
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.is_object() || item.is_array())
                    .map(|(i, item)| (Some((next, Step::Index(i))), item)),
            ),
            _ => {}
        }
        next += 1;
    }
    Ok(())
}

/// One step from a container to what it holds.
#[derive(Clone, Copy)]
enum Step<'a> {
    Key(&'a str),
    Index(usize),
}

/// `steps` run from the field up to the root.
fn path_of(steps: &[Step]) -> String {
    let mut path = String::new();
    for step in steps.iter().rev() {
        match step {
            Step::Key(key) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(key);
            }
            Step::Index(i) => path.push_str(&format!("[{i}]")),
        }
    }
    path
}

/// Generic control methods that can read arbitrary app content back out.
/// `wait` evaluates page script and `batch` carries any of them, so both count.
pub const GENERIC_READ_METHODS: &[&str] = &["eval", "dom", "ax", "screenshot", "wait", "batch"];

/// Name tokens that say a tool destroys something for good, with
/// [`PERMANENCE_TOKENS`] they mark a permanent deletion.
pub const DELETION_TOKENS: &[&str] = &["delete", "deletion", "remove", "erase", "rm", "unlink"];

/// Name tokens that say the destruction cannot be undone.
pub const PERMANENCE_TOKENS: &[&str] = &[
    "permanent",
    "permanently",
    "forever",
    "irreversible",
    "irreversibly",
    "unrecoverable",
];

/// Name tokens that are a permanent deletion on their own.
pub const PERMANENT_DELETION_TOKENS: &[&str] = &["shred", "shredding", "wipe", "wiping"];

/// `Some(reason)` when `name` (a tool name or subject) offers permanent deletion: deleting
/// something so it cannot be restored, emptying the Trash, shredding or wiping. Never offered to
/// an agent on any door; moving to the Trash is a different tool and asks once.
pub fn permanent_deletion(name: &str) -> Option<String> {
    let toks = tokens(name);
    let has = |set: &[&str]| toks.iter().any(|t| set.contains(&t.as_str()));
    let empties_trash = toks
        .windows(2)
        .any(|w| w[0] == "empty" && matches!(w[1].as_str(), "trash" | "bin" | "recycle"));
    if (has(DELETION_TOKENS) && has(PERMANENCE_TOKENS))
        || has(PERMANENT_DELETION_TOKENS)
        || empties_trash
    {
        return Some("permanent deletion is never offered to agents (use the Trash)".to_string());
    }
    None
}

/// One row of the exposure table: a tool's policy, read from its spec fields and never from its
/// description (which is untrusted text and grants nothing). `refusal` is `Some` when the tool is
/// never offered, on any door.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposureRow {
    pub name: String,
    pub effect: Effect,
    pub consequence: Consequence,
    pub ask: Ask,
    pub target: TargetDevice,
    pub callers: BTreeSet<Surface>,
    pub profiles: BTreeSet<String>,
    /// True when the tool's app carries the dictation layer; its subjects get it too.
    pub dictation: bool,
    pub refusal: Option<String>,
}

impl ExposureRow {
    fn of(spec: &ToolSpec, dictation: bool) -> Self {
        let refusal = forbidden_with(&spec.name, dictation)
            .or_else(|| permanent_deletion(&spec.name))
            .or_else(|| match (spec.consequence, spec.ask) {
                (Consequence::IrreversibleDestruction, _) => {
                    Some("deletion that cannot be restored is never offered to agents".to_string())
                }
                (Consequence::Spend | Consequence::Publication, Ask::Never) => Some(format!(
                    "a `{}` tool must ask once before it acts",
                    spec.consequence.wire()
                )),
                _ => None,
            });
        Self {
            name: spec.name.clone(),
            effect: spec.effect,
            consequence: spec.consequence,
            ask: spec.ask,
            target: spec.target.clone(),
            callers: spec.callers.clone(),
            profiles: spec.profiles.clone(),
            dictation,
            refusal,
        }
    }

    /// True when the row is not refused outright and is offered on `surface`.
    pub fn offered_on(&self, surface: Surface) -> bool {
        self.refusal.is_none() && self.callers.contains(&surface)
    }

    /// True when the row is offered to `profile`: its own profile list admits the profile (an
    /// empty list admits every one) and the profile's tool list names the tool.
    pub fn offered_to(&self, profile: &RunProfile) -> bool {
        (self.profiles.is_empty() || self.profiles.contains(&profile.name))
            && profile.allows(&self.name)
    }
}

/// The one reviewed table of tools. It is built from specs registered in code (no tool is
/// imported at run time) and feeds the engine's child run, the `pulse` CLI and `pulse-gateway`
/// alike, so the three never differ on what exists, what it costs or whether it asks.
#[derive(Debug, Clone, Default)]
pub struct ExposureTable {
    rows: BTreeMap<String, ExposureRow>,
}

/// Decides one call of `tool` against the rows of `specs` alone.
pub fn admit(specs: &[ToolSpec], tool: &str, caller: &Caller) -> Result<(), ToolError> {
    ExposureTable::from_specs(specs, &[])
        .decide(tool, None, caller)
        .map(|_| ())
}

impl ExposureTable {
    /// Build the table. `dictation_apps` are the app names whose tools also get the dictation
    /// layer ([`forbidden_with`]); the app of a tool is the text before the first `.`.
    pub fn from_specs<'a>(
        specs: impl IntoIterator<Item = &'a ToolSpec>,
        dictation_apps: &[String],
    ) -> Self {
        let rows = specs
            .into_iter()
            .map(|s| {
                let app = s.name.split('.').next().unwrap_or("");
                let dictation = dictation_apps.iter().any(|a| a == app);
                (s.name.clone(), ExposureRow::of(s, dictation))
            })
            .collect();
        Self { rows }
    }

    /// Add or replace one row, for a tool registered after the table was built.
    pub fn insert(&mut self, spec: &ToolSpec, dictation: bool) {
        self.rows
            .insert(spec.name.clone(), ExposureRow::of(spec, dictation));
    }

    pub fn row(&self, tool: &str) -> Option<&ExposureRow> {
        self.rows.get(tool)
    }

    /// Every row, by name, refused ones included, so a review sees what is held back and why.
    pub fn rows(&self) -> impl Iterator<Item = &ExposureRow> {
        self.rows.values()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The rows offered on `surface` (and, when given, to `profile`), by name.
    pub fn visible(&self, surface: Surface, profile: Option<&RunProfile>) -> Vec<&ExposureRow> {
        self.rows
            .values()
            .filter(|r| r.offered_on(surface) && profile.is_none_or(|p| r.offered_to(p)))
            .collect()
    }

    /// Decide one call. `subject` is the tool's inner verb, if it carries one. The caller's door
    /// and run profile, when it has them, must admit the tool; a caller with neither is judged on
    /// the hard rules and the row's refusal alone.
    pub fn decide(
        &self,
        tool: &str,
        subject: Option<&str>,
        caller: &Caller,
    ) -> Result<&ExposureRow, ToolError> {
        let row = self
            .rows
            .get(tool)
            .ok_or_else(|| ToolError::new(ERR_UNKNOWN_TOOL, format!("no tool `{tool}`")))?;
        if let Some(why) = &row.refusal {
            return Err(ToolError::new(ERR_NOT_EXPOSED, why.clone()));
        }
        let subject_refusal = subject
            .and_then(|s| forbidden_with(s, row.dictation).or_else(|| permanent_deletion(s)));
        if let Some(why) = subject_refusal {
            return Err(ToolError::new(ERR_NOT_EXPOSED, why));
        }
        if let Some(surface) = caller.surface {
            if !row.callers.contains(&surface) {
                return Err(ToolError::new(
                    ERR_NOT_ALLOWED,
                    format!("`{tool}` is not offered on {}", surface.label()),
                ));
            }
        }
        if let Some(profile) = &caller.profile {
            if !row.offered_to(profile) {
                return Err(ToolError::new(
                    ERR_NOT_ALLOWED,
                    format!("`{tool}` is not in profile `{}`", profile.name),
                ));
            }
        }
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forbidden_field_is_refused_at_any_depth() {
        let fields = ["approval_token", "override_cap"];
        for (args, path) in [
            (r#"{"override_cap":true}"#, "override_cap"),
            (
                r#"{"params":{"override_cap":false}}"#,
                "params.override_cap",
            ),
            (
                r#"{"a":[1,{"b":{"approval_token":"secret-value"}}]}"#,
                "a[1].b.approval_token",
            ),
            (r#"[[{"approval_token":null}]]"#, "[0][0].approval_token"),
        ] {
            let args: Value = serde_json::from_str(args).unwrap();
            let refused = refuse_fields(&args, &fields).unwrap_err();
            assert_eq!(refused.code, ERR_NOT_ALLOWED, "{path}");
            assert!(refused.message.contains(&format!("`{path}`")), "{path}");
            assert!(!refused.message.contains("secret-value"), "{path}");
        }
        // Values, other spellings and longer names are not the field.
        let ordinary: Value = serde_json::from_str(
            r#"{"prompt":"override_cap","params":{"Override_Cap":1,"override_capacity":2},"a":["approval_token"]}"#,
        )
        .unwrap();
        assert!(refuse_fields(&ordinary, &fields).is_ok());
    }

    /// A path kept per item would need 100 GB here (a 1 MiB key over 100,000 numbers).
    #[test]
    fn a_long_key_over_many_items_does_not_multiply_memory() {
        let key = "k".repeat(1 << 20);
        let mut args = serde_json::json!({});
        args[key.as_str()] = Value::Array(vec![Value::from(0); 100_000]);
        assert!(refuse_fields(&args, &["override_cap"]).is_ok());
    }

    #[test]
    fn pasteboard_is_refused_for_every_app() {
        for name in [
            "clipboard.read",
            "paste_text",
            "pasteboard",
            "genright.command:paste",
        ] {
            assert!(forbidden(name).is_some(), "{name}");
            assert!(forbidden_with(name, true).is_some(), "{name}");
        }
    }

    #[test]
    fn dictation_words_are_refused_only_for_a_dictation_app() {
        for name in [
            "history",
            "chat_history",
            "delivery_status",
            "start_dictation",
            "push_to_talk",
            "recent_transcripts",
        ] {
            assert!(
                forbidden(name).is_none(),
                "{name} must stay open for other apps"
            );
            assert!(
                forbidden_with(name, true).is_some(),
                "{name} must stay closed for dictation"
            );
        }
        assert!(forbidden_with("list_models", true).is_none());
    }

    #[test]
    fn camel_case_names_split_like_snake_case() {
        let t = |n: &str| tokens(n);
        assert_eq!(t("pasteText"), ["paste", "text"]);
        assert_eq!(t("StartDictation"), ["start", "dictation"]);
        assert_eq!(t("PTTStart"), ["ptt", "start"]);
        assert_eq!(t("recentTranscripts"), ["recent", "transcripts"]);
        assert_eq!(t("paste2text"), ["paste", "2", "text"]);
        assert_eq!(
            t("genright.command:startCapture"),
            ["genright", "command", "start", "capture"]
        );
        assert_eq!(t("snake_case-kebab"), ["snake", "case", "kebab"]);
        assert_eq!(t("HTTPServer"), ["http", "server"]);
        assert!(t("").is_empty() && t("__..").is_empty());
    }

    #[test]
    fn camel_case_pasteboard_names_are_refused_for_every_app() {
        for name in [
            "pasteText",
            "PasteText",
            "readPasteboard",
            "getClipboard",
            "clipboardRead",
            "PASTE",
            "genright.command:pasteText",
            "getclipboardtext",
            "READPASTEBOARD",
            "pasting2",
        ] {
            assert!(forbidden(name).is_some(), "{name}");
            assert!(forbidden_with(name, true).is_some(), "{name}");
        }
    }

    #[test]
    fn camel_case_dictation_names_are_refused_only_for_a_dictation_app() {
        for name in [
            "startDictation",
            "chatHistory",
            "deliveryStatus",
            "pushToTalk",
            "PushToTalk",
            "recentTranscripts",
            "lastTranscript",
            "startCapture",
            "stopCapture",
            "PTTStart",
            "heardright.command:startDictation",
        ] {
            assert!(
                forbidden(name).is_none(),
                "{name} must stay open for other apps"
            );
            assert!(forbidden_with(name, true).is_some(), "{name}");
        }
    }

    #[test]
    fn camel_case_hardening_does_not_refuse_ordinary_names() {
        for name in [
            "listModels",
            "modelStatus",
            "pasteurize",
            "startServer",
            "captureScreen",
            "pushNotification",
            "talkToModel",
            "lastModified",
        ] {
            // `pasteurize` is one token, not `paste`; the dictation layer keeps its phrases.
            assert!(forbidden_with(name, true).is_none(), "{name}");
        }
    }
}
