//! Lexical extractors for the languages the legacy scanner read line by line.
//!
//! Port of the per-language parts of `blueprint/src/graph/language-extractors.mjs`: Swift, the
//! native C family (including Objective-C methods), shell, PowerShell, batch, VBScript, NSIS and
//! Inno Setup symbols; their relative include and source imports; and the call-name harvest each
//! of those languages uses. These run in the lexical layer, so a file whose AST parse failed still
//! has symbols.

use super::{block_end, FileRecord};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

/// One symbol read from a line: its short name, qualified name, kind, labels and line range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexicalSymbol {
    pub name: String,
    pub qualified: String,
    pub kind: &'static str,
    pub labels: Vec<String>,
    pub start: usize,
    pub end: usize,
}

macro_rules! pattern {
    ($name:ident, $source:literal) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($source).expect("language extractor pattern"));
    };
}

pattern!(
    SWIFT_TYPE,
    r"^\s*(?:(?:public|private|internal|fileprivate|open|final|indirect|nonisolated)\s+)*(class|struct|enum|protocol|actor)\s+([A-Za-z_]\w*)\b"
);
pattern!(SWIFT_EXTENSION, r"^\s*extension\s+([A-Za-z_]\w*)\b[^\{]*\{");
pattern!(
    SWIFT_FUNCTION,
    r"^\s*(?:(?:public|private|internal|fileprivate|open|final|static|class|mutating|nonmutating|override|required|convenience|nonisolated)\s+)*func\s+([A-Za-z_]\w*)\s*(?:<[^>]+>)?\s*\("
);
pattern!(OBJC_IMPLEMENTATION, r"^\s*@implementation\s+([A-Za-z_]\w*)");
pattern!(OBJC_END, r"^\s*@end\b");
pattern!(
    OBJC_METHOD,
    r"^\s*[-+]\s*\([^)]*\)\s*([A-Za-z_]\w*)[^\{]*\{"
);
pattern!(
    NATIVE_TYPE,
    r"^\s*(?:typedef\s+)?(class|struct|enum)\s+([A-Za-z_]\w*)\b"
);
pattern!(
    NATIVE_FUNCTION,
    r"^\s*((?:(?:static|inline|extern|virtual|constexpr|const|unsigned|signed)\s+)*(?:[A-Za-z_]\w*(?:::\w+)?(?:\s*[*&])?\s+)+)([A-Za-z_]\w*(?:::\w+)*)\s*\([^;{}]*\)\s*([;{])"
);
pattern!(
    SH_FUNCTION,
    r"^\s*(?:(function)\s+)?([A-Za-z_][\w-]*)\s*(\(\s*\))?\s*\{"
);
pattern!(
    PS_FUNCTION,
    r"(?i)^\s*function\s+([A-Za-z_][\w-]*)\b[^\{]*\{"
);
pattern!(BAT_LABEL, r"^:([A-Za-z_][\w.-]*)\s*$");
pattern!(
    VBS_ROUTINE,
    r"(?i)^\s*(?:(?:Public|Private)\s+)?(?:Sub|Function)\s+([A-Za-z_]\w*)\b"
);
pattern!(VBS_END, r"(?i)^\s*End\s+(?:Sub|Function)\b");
pattern!(NSIS_FUNCTION, r"(?i)^\s*Function\s+([A-Za-z_.][\w.-]*)\s*$");
pattern!(
    NSIS_SECTION,
    r#"(?i)^\s*Section\s+(?:"[^"]*"\s+)?([A-Za-z_.][\w.-]*)\s*$"#
);
pattern!(INNO_SECTION, r"^\s*\[([^\]]+)\]\s*$");
pattern!(
    INNO_ROUTINE,
    r"(?i)^\s*(?:procedure|function)\s+([A-Za-z_]\w*)\b"
);
pattern!(PASCAL_QUOTED, r"'[^']*'");
pattern!(PASCAL_BEGIN, r"(?i)\bbegin\b");
pattern!(PASCAL_END, r"(?i)\bend\b");
pattern!(NATIVE_INCLUDE, r#"^\s*#\s*(?:include|import)\s*"([^"]+)""#);
pattern!(SH_SOURCE, r#"^\s*(?:source|\.)\s+["']?([^"'\s]+)["']?"#);
pattern!(PS_SOURCE, r#"^\s*\.\s+["']?([^"'\s]+)["']?"#);
pattern!(PS_SCRIPT_ROOT, r"(?i)^\$PSScriptRoot[\\/]");
pattern!(
    BAT_CALL_IMPORT,
    r#"(?i)^\s*call\s+["']?([^:"'\s][^"'\s]*\.(?:bat|cmd))["']?"#
);
pattern!(NSIS_INCLUDE, r#"(?i)^\s*!include\s+"([^"]+)""#);
pattern!(INNO_INCLUDE, r#"(?i)^\s*#include\s+["']([^"']+)["']"#);
pattern!(BAT_CALL, r"(?i)\bcall\s+:(\w+)\b");
pattern!(VBS_CALL, r"(?i)\b(?:Call\s+)?(\w+)\s*\(");
pattern!(NSIS_CALL, r"(?i)\bCall\s+(\w+)\b");
pattern!(INNO_CALL, r"(?i)(?:\.|\b)(\w+)\s*\(");

const NATIVE_EXTENSIONS: &[&str] = &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx", "m", "mm"];

const NATIVE_STATEMENT_WORDS: &[&str] = &[
    "return",
    "else",
    "case",
    "goto",
    "throw",
    "delete",
    "new",
    "typedef",
    "using",
    "namespace",
    "if",
    "for",
    "while",
    "switch",
    "do",
    "sizeof",
    "catch",
    "try",
];

const SHELL_KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "do", "done", "case", "esac", "while", "until", "for",
    "select", "function", "in", "time", "coproc",
];

const SHELL_BUILTINS: &[&str] = &[
    "echo",
    "printf",
    "cd",
    "pwd",
    "exit",
    "return",
    "export",
    "unset",
    "local",
    "readonly",
    "declare",
    "typeset",
    "set",
    "shift",
    "test",
    "true",
    "false",
    "read",
    "eval",
    "exec",
    "source",
    "trap",
    "wait",
    "kill",
    "alias",
    "unalias",
    "type",
    "command",
    "builtin",
    "let",
    "break",
    "continue",
    "getopts",
    "umask",
    "ulimit",
    "cat",
    "grep",
    "sed",
    "awk",
    "ls",
    "rm",
    "cp",
    "mv",
    "mkdir",
    "touch",
    "chmod",
    "chown",
    "find",
    "xargs",
    "sort",
    "uniq",
    "head",
    "tail",
    "tr",
    "cut",
    "wc",
    "tee",
    "curl",
    "wget",
    "tar",
    "git",
    "make",
    "sudo",
    "env",
    "which",
    "dirname",
    "basename",
    "date",
    "sleep",
    "write-host",
    "write-output",
    "write-error",
    "write-verbose",
    "set-location",
    "get-item",
    "get-childitem",
    "new-item",
    "remove-item",
    "test-path",
    "join-path",
    "param",
    "foreach-object",
    "where-object",
    "select-object",
];

/// Whether this extension's symbols, imports and calls come from the lexical extractors here.
pub fn handles(extension: &str) -> bool {
    matches!(
        extension,
        "swift" | "sh" | "bash" | "ps1" | "bat" | "cmd" | "vbs" | "nsi" | "nsh" | "iss"
    ) || NATIVE_EXTENSIONS.contains(&extension)
}

/// Extensions that have no tree-sitter grammar but are scanned as source.
pub fn is_lexical_only(extension: &str) -> bool {
    matches!(
        extension,
        "ps1" | "bat" | "cmd" | "vbs" | "nsi" | "nsh" | "iss"
    )
}

/// The language name a lexical-only extension is reported under.
pub fn lexical_language(extension: &str) -> Option<&'static str> {
    match extension {
        "ps1" => Some("powershell"),
        "bat" | "cmd" => Some("batch"),
        "vbs" => Some("vbscript"),
        "nsi" | "nsh" => Some("nsis"),
        "iss" => Some("inno_setup"),
        _ => None,
    }
}

fn title_case(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn symbol(
    kind: &'static str,
    name: &str,
    qualified: &str,
    labels: &[&str],
    start: usize,
    end: usize,
) -> LexicalSymbol {
    LexicalSymbol {
        name: name.to_owned(),
        qualified: qualified.to_owned(),
        kind,
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        start,
        end,
    }
}

fn swift_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    let mut types: Vec<(String, usize)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let line_no = index + 1;
        while types.last().is_some_and(|(_, end)| line_no > *end) {
            types.pop();
        }
        if let Some(found) = SWIFT_TYPE.captures(line) {
            let name = found[2].to_owned();
            let end = block_end(lines, index);
            out.push(symbol(
                "class",
                &name,
                &name,
                &["Class", &title_case(&found[1])],
                line_no,
                end,
            ));
            types.push((name, end));
            continue;
        }
        if let Some(found) = SWIFT_EXTENSION.captures(line) {
            types.push((found[1].to_owned(), block_end(lines, index)));
            continue;
        }
        if let Some(found) = SWIFT_FUNCTION.captures(line) {
            let name = found[1].to_owned();
            let (qualified, label) = match types.last() {
                Some((owner, _)) => (format!("{owner}.{name}"), "Method"),
                None => (name.clone(), "Function"),
            };
            out.push(symbol(
                "symbol",
                &name,
                &qualified,
                &[label],
                line_no,
                block_end(lines, index),
            ));
        }
    }
    out
}

fn native_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    let mut objc_type: Option<String> = None;
    for (index, line) in lines.iter().enumerate() {
        let line_no = index + 1;
        if let Some(found) = OBJC_IMPLEMENTATION.captures(line) {
            objc_type = Some(found[1].to_owned());
            continue;
        }
        if OBJC_END.is_match(line) {
            objc_type = None;
            continue;
        }
        if let Some(owner) = &objc_type {
            if let Some(found) = OBJC_METHOD.captures(line) {
                let name = found[1].to_owned();
                out.push(symbol(
                    "symbol",
                    &name,
                    &format!("{owner}.{name}"),
                    &["Method"],
                    line_no,
                    block_end(lines, index),
                ));
                continue;
            }
        }
        if let Some(found) = NATIVE_TYPE.captures(line) {
            let name = found[2].to_owned();
            out.push(symbol(
                "class",
                &name,
                &name,
                &["Class", &title_case(&found[1])],
                line_no,
                block_end(lines, index),
            ));
        }
        let Some(found) = NATIVE_FUNCTION.captures(line) else {
            continue;
        };
        let first_word = found[1]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(|c: char| c == '*' || c == '&');
        let qualified = found[2].replace("::", ".");
        let name = qualified.rsplit('.').next().unwrap_or("").to_owned();
        if NATIVE_STATEMENT_WORDS.contains(&first_word)
            || NATIVE_STATEMENT_WORDS.contains(&name.as_str())
            || name.is_empty()
        {
            continue;
        }
        let end = if &found[3] == ";" {
            line_no
        } else {
            block_end(lines, index)
        };
        out.push(symbol(
            "symbol",
            &name,
            &qualified,
            &["Function"],
            line_no,
            end,
        ));
    }
    out
}

fn shell_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(found) = SH_FUNCTION.captures(line) else {
            continue;
        };
        let name = found[2].to_owned();
        let declared = found.get(1).is_some() || found.get(3).is_some();
        if !declared || SHELL_KEYWORDS.contains(&name.as_str()) {
            continue;
        }
        out.push(symbol(
            "symbol",
            &name,
            &name,
            &["Function"],
            index + 1,
            block_end(lines, index),
        ));
    }
    out
}

fn powershell_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(found) = PS_FUNCTION.captures(line) {
            let name = found[1].to_owned();
            out.push(symbol(
                "symbol",
                &name,
                &name,
                &["Function"],
                index + 1,
                block_end(lines, index),
            ));
        }
    }
    out
}

fn batch_block_end(lines: &[&str], start: usize) -> usize {
    lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| BAT_LABEL.is_match(line))
        .map(|(index, _)| index)
        .unwrap_or(lines.len())
}

fn batch_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(found) = BAT_LABEL.captures(line) {
            let name = found[1].to_owned();
            out.push(symbol(
                "symbol",
                &name,
                &name,
                &["Function"],
                index + 1,
                batch_block_end(lines, index),
            ));
        }
    }
    out
}

fn vbs_block_end(lines: &[&str], start: usize) -> usize {
    lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| VBS_END.is_match(line))
        .map(|(index, _)| index + 1)
        .unwrap_or(start + 1)
}

fn vbs_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(found) = VBS_ROUTINE.captures(line) {
            let name = found[1].to_owned();
            out.push(symbol(
                "symbol",
                &name,
                &name,
                &["Function"],
                index + 1,
                vbs_block_end(lines, index),
            ));
        }
    }
    out
}

fn named_end(lines: &[&str], start: usize, token: &str) -> usize {
    let pattern =
        Regex::new(&format!(r"(?i)^\s*{}\b", regex::escape(token))).expect("named end pattern");
    lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| pattern.is_match(line))
        .map(|(index, _)| index + 1)
        .unwrap_or(start + 1)
}

fn nsis_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let function = NSIS_FUNCTION.captures(line);
        let section = NSIS_SECTION.captures(line);
        let (found, label, end_token) = match (function, section) {
            (Some(found), _) => (found, "Function", "FunctionEnd"),
            (None, Some(found)) => (found, "Section", "SectionEnd"),
            (None, None) => continue,
        };
        let name = found[1].to_owned();
        out.push(symbol(
            "symbol",
            &name,
            &name,
            &[label],
            index + 1,
            named_end(lines, index, end_token),
        ));
    }
    out
}

fn pascal_routine_end(lines: &[&str], start: usize) -> usize {
    let mut depth: i64 = 0;
    let mut opened = false;
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        let cleaned = PASCAL_QUOTED.replace_all(line, "");
        let begins = PASCAL_BEGIN.find_iter(&cleaned).count() as i64;
        let ends = PASCAL_END.find_iter(&cleaned).count() as i64;
        if begins > 0 {
            opened = true;
        }
        depth += begins - ends;
        if opened && depth <= 0 {
            return index + 1;
        }
    }
    start + 1
}

fn inno_symbols(lines: &[&str]) -> Vec<LexicalSymbol> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(found) = INNO_SECTION.captures(line) {
            let name = found[1].to_owned();
            out.push(symbol(
                "symbol",
                &name,
                &format!("section.{name}"),
                &["Section"],
                index + 1,
                index + 1,
            ));
            continue;
        }
        if let Some(found) = INNO_ROUTINE.captures(line) {
            let name = found[1].to_owned();
            out.push(symbol(
                "symbol",
                &name,
                &name,
                &["Function"],
                index + 1,
                pascal_routine_end(lines, index),
            ));
        }
    }
    out
}

/// The symbols one of the handled languages declares, read from its lines.
pub fn extract_symbols(extension: &str, lines: &[&str]) -> Vec<LexicalSymbol> {
    match extension {
        "swift" => swift_symbols(lines),
        "sh" | "bash" => shell_symbols(lines),
        "ps1" => powershell_symbols(lines),
        "bat" | "cmd" => batch_symbols(lines),
        "vbs" => vbs_symbols(lines),
        "nsi" | "nsh" => nsis_symbols(lines),
        "iss" => inno_symbols(lines),
        other if NATIVE_EXTENSIONS.contains(&other) => native_symbols(lines),
        _ => Vec::new(),
    }
}

/// The relative import specifiers of a handled file family, or `None` when the crate's generic
/// specifier extraction applies. Includes, `source` lines and `call` lines name files, not modules.
pub fn import_specifiers(extension: &str, lines: &[&str]) -> Option<Vec<String>> {
    let first = |pattern: &Regex, line: &str| {
        pattern
            .captures(line)
            .and_then(|found| found.get(1))
            .map(|found| found.as_str().to_owned())
    };
    let mut found: BTreeSet<String> = BTreeSet::new();
    match extension {
        "sh" | "bash" => {
            found.extend(lines.iter().filter_map(|line| first(&SH_SOURCE, line)));
        }
        "ps1" => {
            found.extend(lines.iter().filter_map(|line| {
                first(&PS_SOURCE, line)
                    .map(|specifier| PS_SCRIPT_ROOT.replace(&specifier, "./").into_owned())
            }));
        }
        "bat" | "cmd" => {
            found.extend(
                lines
                    .iter()
                    .filter_map(|line| first(&BAT_CALL_IMPORT, line)),
            );
        }
        "nsi" | "nsh" => {
            found.extend(lines.iter().filter_map(|line| first(&NSIS_INCLUDE, line)));
        }
        "iss" => {
            found.extend(lines.iter().filter_map(|line| first(&INNO_INCLUDE, line)));
        }
        other if NATIVE_EXTENSIONS.contains(&other) => {
            found.extend(lines.iter().filter_map(|line| first(&NATIVE_INCLUDE, line)));
        }
        _ => return None,
    }
    Some(found.into_iter().collect())
}

/// Resolve a file-relative specifier to a scanned file, as `resolveRelativeFile` did.
pub fn resolve_relative_file(
    source_path: &str,
    specifier: &str,
    files: &BTreeMap<String, &FileRecord>,
) -> Option<String> {
    let directory = source_path
        .rsplit_once('/')
        .map(|(directory, _)| directory)
        .unwrap_or("");
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let normalized = specifier.replace('\\', "/");
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let candidate = parts.join("/");
    (candidate != source_path && files.contains_key(&candidate)).then_some(candidate)
}

fn command_position_words(body: &str) -> Vec<String> {
    let mut found: BTreeSet<String> = BTreeSet::new();
    for line in body.lines() {
        let code = line.split('#').next().unwrap_or("");
        let segments = code.split(|c: char| matches!(c, ';' | '|' | '&' | '(' | ')' | '{' | '`'));
        for segment in segments {
            let mut rest = segment.trim_start();
            loop {
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                    .collect();
                if SHELL_KEYWORDS.contains(&word.as_str()) || word == "!" {
                    rest = rest[word.len()..].trim_start();
                    continue;
                }
                let first = word.chars().next();
                if first.is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && !SHELL_BUILTINS.contains(&word.to_ascii_lowercase().as_str())
                {
                    found.insert(word);
                }
                break;
            }
        }
    }
    found.into_iter().collect()
}

/// The names a handled language's body calls, or `None` when the crate's generic call-name
/// harvest applies.
pub fn call_names(extension: &str, body: &str) -> Option<Vec<String>> {
    let harvest = |pattern: &Regex| -> Vec<String> {
        let names: BTreeSet<String> = pattern
            .captures_iter(body)
            .filter_map(|found| found.get(1).map(|name| name.as_str().to_owned()))
            .collect();
        names.into_iter().collect()
    };
    match extension {
        "sh" | "bash" | "ps1" => Some(command_position_words(body)),
        "bat" | "cmd" => Some(harvest(&BAT_CALL)),
        "vbs" => Some(harvest(&VBS_CALL)),
        "nsi" | "nsh" => Some(harvest(&NSIS_CALL)),
        "iss" => Some(harvest(&INNO_CALL)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swift_types_and_methods_are_qualified() {
        let lines = ["struct Box {", "    func open() {", "    }", "}"];
        let symbols = extract_symbols("swift", &lines);
        assert_eq!(symbols[0].qualified, "Box");
        assert_eq!(symbols[0].labels, vec!["Class", "Struct"]);
        assert_eq!(symbols[1].qualified, "Box.open");
        assert_eq!(symbols[1].labels, vec!["Method"]);
    }

    #[test]
    fn native_functions_skip_statements() {
        let lines = [
            "int add(int a, int b) {",
            "    return add(a, b);",
            "}",
            "} else if (x) {",
        ];
        let symbols = extract_symbols("c", &lines);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "add");
    }

    #[test]
    fn shell_functions_need_a_declaration_form() {
        let lines = ["build() {", "}", "function deploy {", "}", "else {"];
        let names: Vec<String> = extract_symbols("sh", &lines)
            .into_iter()
            .map(|symbol| symbol.name)
            .collect();
        assert_eq!(names, vec!["build", "deploy"]);
    }

    #[test]
    fn batch_labels_end_at_the_next_label() {
        let lines = [":one", "echo 1", ":two", "echo 2"];
        let symbols = extract_symbols("bat", &lines);
        assert_eq!(symbols[0].end, 2);
        assert_eq!(symbols[1].end, 4);
    }

    #[test]
    fn includes_are_collected_for_the_native_family() {
        let lines = ["#include \"a.h\"", "#include <stdio.h>"];
        assert_eq!(import_specifiers("c", &lines), Some(vec!["a.h".to_owned()]));
        assert_eq!(import_specifiers("rs", &lines), None);
    }

    #[test]
    fn shell_call_names_use_command_position_only() {
        let names = call_names("sh", "if build; then echo hi; fi\nrun_tests --all").expect("names");
        assert_eq!(names, vec!["build", "run_tests"]);
    }
}
