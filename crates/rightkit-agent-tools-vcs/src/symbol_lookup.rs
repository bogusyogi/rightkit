//! `search` with `symbol` (`harness_options::symbol`): the definition of a name, with its lines as
//! `read_file` prints them, in one call.
//!
//! `symbol_index` says which files can define the name. Those are read and parsed for each lookup, so
//! every span comes from the file as it is now.

use crate::context::ToolContext;
use crate::read_file::{show_span, version_tag, PathAccess};
use crate::symbol_index;
use crate::syntax::{self, Lang, Step};
use crate::tool_trait::ToolResult;
use rightkit_agent_syntax::Node;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const LANGUAGES: &str = "Rust, Python, Go, JavaScript, TypeScript";

const DEADLINE: Duration = Duration::from_secs(5);
const MAX_HITS: usize = 200;
const MAX_LISTED: usize = 20;
/// Several definitions are all shown when they are this few and this short together.
const MAX_SHOWN_DEFINITIONS: usize = 3;
const MAX_SHOWN_LINES_TOGETHER: usize = 120;
/// Longest single definition shown; the rest is a `read_file` away.
const MAX_BODY_LINES: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Definition {
    kind: &'static str,
    /// Enclosing names, outermost first; one entry holds alternatives (an impl's type and trait).
    containers: Vec<Vec<String>>,
    name: String,
    /// 1-based, inclusive.
    first_line: usize,
    last_line: usize,
}

impl Definition {
    fn label(&self) -> String {
        let mut label = String::from(self.kind);
        label.push(' ');
        for container in &self.containers {
            if let Some(name) = container.first() {
                label.push_str(name);
                label.push_str("::");
            }
        }
        label.push_str(&self.name);
        label
    }

    fn lines(&self) -> usize {
        self.last_line + 1 - self.first_line
    }

    /// Whether the qualifiers name enclosing items or modules, in order and possibly with gaps.
    /// Folders and the file name count as the outermost containers.
    fn is_within(&self, file: &str, qualifiers: &[&str]) -> bool {
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let mut outward = self
            .containers
            .iter()
            .rev()
            .cloned()
            .chain(stem.rsplit('/').map(|part| vec![part.to_string()]));
        qualifiers
            .iter()
            .rev()
            .all(|wanted| outward.any(|names| names.iter().any(|name| name == wanted)))
    }
}

/// `hir::Parser::parse()` as `(["hir", "Parser"], "parse")`.
fn split_symbol(symbol: &str) -> Option<(Vec<&str>, &str)> {
    let bare = symbol.split(['(', ' ']).next().unwrap_or_default();
    let mut parts: Vec<&str> = bare
        .split([':', '.', '#'])
        .filter(|part| !matches!(*part, "" | "crate" | "self" | "super"))
        .collect();
    let name = parts.pop()?;
    Some((parts, name))
}

fn definition_kind(lang: Lang, node: Node<'_>) -> Option<&'static str> {
    let kind = node.kind();
    Some(match lang {
        Lang::Rust => match kind {
            "function_item" | "function_signature_item" => "fn",
            "struct_item" => "struct",
            "enum_item" => "enum",
            "enum_variant" => "variant",
            "union_item" => "union",
            "trait_item" => "trait",
            "type_item" | "associated_type" => "type",
            "mod_item" => "mod",
            "const_item" => "const",
            "static_item" => "static",
            "macro_definition" => "macro",
            _ => return None,
        },
        Lang::Python => match kind {
            "function_definition" => "def",
            "class_definition" => "class",
            _ => return None,
        },
        Lang::Go => match kind {
            "function_declaration" | "method_declaration" => "func",
            "type_spec" | "type_alias" => "type",
            _ => return None,
        },
        Lang::JavaScript | Lang::TypeScript | Lang::Tsx => match kind {
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                "function"
            }
            "class_declaration" | "abstract_class_declaration" => "class",
            "method_definition" | "method_signature" | "abstract_method_signature" => "method",
            "interface_declaration" => "interface",
            "type_alias_declaration" => "type",
            "enum_declaration" => "enum",
            "variable_declarator" | "public_field_definition" => {
                let value = node.child_by_field_name("value")?;
                match value.kind() {
                    "arrow_function" | "function_expression" | "generator_function" => "function",
                    "class" => "class",
                    _ => return None,
                }
            }
            _ => return None,
        },
    })
}

/// The names `node` adds to the path of what is inside it.
fn container_names(lang: Lang, node: Node<'_>, source: &str) -> Option<Vec<String>> {
    let named = |field: &str| syntax::field_text(node, field, source).map(str::to_string);
    match (lang, node.kind()) {
        (Lang::Rust, "impl_item") => Some(
            ["type", "trait"]
                .iter()
                .filter_map(|field| node.child_by_field_name(field))
                .map(|child| syntax::rust_type_name(child, source))
                .collect(),
        ),
        (Lang::Rust, "trait_item" | "mod_item" | "enum_item" | "function_item")
        | (Lang::Python, "class_definition" | "function_definition")
        | (
            Lang::JavaScript | Lang::TypeScript | Lang::Tsx,
            "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "internal_module"
            | "module",
        ) => named("name").map(|name| vec![name]),
        _ => None,
    }
}

/// `Parser` for the receiver `(p *Parser[T])`.
fn go_receiver(node: Node<'_>, source: &str) -> Option<String> {
    let receiver = syntax::field_text(node, "receiver", source)?;
    let inner = receiver.trim_matches(['(', ')', ' ']);
    let before_generics = inner.split('[').next().unwrap_or(inner).trim_end();
    let name = before_generics.rsplit([' ', '*']).next()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// Every definition of `name` in one file, in file order. Tree-sitter keeps going past a syntax
/// error, so the definitions around a broken one are still found.
#[cfg(test)]
fn definitions(lang: Lang, source: &str, name: &str) -> Vec<Definition> {
    definitions_and_names(lang, source, name).map_or_else(Vec::new, |(found, _)| found)
}

/// [`definitions`], and the hash of every name the file defines. `None` when it cannot be parsed.
fn definitions_and_names(
    lang: Lang,
    source: &str,
    name: &str,
) -> Option<(Vec<Definition>, Vec<u32>)> {
    let tree = syntax::parse(lang, source)?;
    let mut names = Vec::new();
    let mut containers: Vec<Vec<String>> = Vec::new();
    let mut found = Vec::new();
    syntax::walk(tree.root_node(), |step, node| {
        let container = container_names(lang, node, source);
        if matches!(step, Step::Leave) {
            if container.is_some() {
                containers.pop();
            }
            return false;
        }
        if let Some(kind) = definition_kind(lang, node) {
            let defined = syntax::field_text(node, "name", source);
            names.extend(defined.map(symbol_index::word_hash));
            if defined == Some(name) {
                let mut within = containers.clone();
                if node.kind() == "method_declaration" {
                    within.extend(go_receiver(node, source).map(|receiver| vec![receiver]));
                }
                let (start, end) = (node.start_position(), node.end_position());
                // A node that ends in a line break ends at column 0 of the line after it.
                let last_row = if end.column == 0 && end.row > start.row {
                    end.row - 1
                } else {
                    end.row
                };
                found.push(Definition {
                    kind,
                    containers: within,
                    name: name.to_string(),
                    first_line: start.row + 1,
                    last_line: last_row + 1,
                });
            }
        }
        if let Some(names) = container {
            containers.push(names);
        }
        true
    });
    Some((found, names))
}

struct Hit {
    path: PathBuf,
    file: String,
    definition: Definition,
    /// Digest of the text the span was found in.
    content_digest: [u8; 32],
}

impl Hit {
    fn listed(&self) -> String {
        format!(
            "{}:{}-{} {}",
            self.file,
            self.definition.first_line,
            self.definition.last_line,
            self.definition.label()
        )
    }
}

#[derive(Default)]
struct Scan {
    hits: Vec<Hit>,
    /// Definitions of the bare name that the qualifiers rule out.
    elsewhere: Vec<String>,
    files: usize,
    stopped: Option<&'static str>,
    /// Vendored folders were not looked in.
    left_out: bool,
}

fn scan(ctx: &ToolContext, root: &Path, qualifiers: &[&str], name: &str, vendored: bool) -> Scan {
    let deadline = Instant::now() + DEADLINE;
    let candidates = symbol_index::candidates(ctx, root, name, deadline, vendored);
    let mut scan = Scan {
        files: candidates.considered,
        stopped: candidates.stopped,
        left_out: candidates.left_out,
        ..Scan::default()
    };
    for file in &candidates.files {
        if ctx
            .cancel_rx
            .as_ref()
            .is_some_and(|receiver| *receiver.borrow())
        {
            scan.stopped = Some("cancelled");
            break;
        }
        if Instant::now() > deadline {
            scan.stopped = Some("5 s deadline reached; give a path");
            break;
        }
        if scan.hits.len() >= MAX_HITS {
            scan.stopped = Some("200 definitions found; qualify the name or give a path");
            break;
        }
        let Some((path, source)) = symbol_index::readable(ctx, file) else {
            continue;
        };
        let Some(lang) = Lang::of(&path).filter(|_| source.contains(name)) else {
            continue;
        };
        let Some((found, names)) = definitions_and_names(lang, &source, name) else {
            continue;
        };
        candidates.learn(file, symbol_index::content_hash(source.as_bytes()), names);
        let content_digest = rightkit_crypto::sha256(source.as_bytes());
        for definition in found {
            let hit = Hit {
                path: path.clone(),
                file: file.clone(),
                definition,
                content_digest,
            };
            if hit.definition.is_within(file, qualifiers) {
                scan.hits.push(hit);
            } else {
                scan.elsewhere.push(hit.listed());
            }
        }
    }
    scan
}

/// One definition: a `path:first-last` header, then its lines.
fn show(ctx: &ToolContext, hit: &Hit) -> Result<String, String> {
    let definition = &hit.definition;
    let wanted = definition.lines().min(MAX_BODY_LINES);
    let span = show_span(ctx, &hit.path, definition.first_line, wanted)?;
    if span.content_digest != hit.content_digest {
        return Err(format!(
            "'{}' changed during the lookup; search again.",
            hit.file
        ));
    }
    let tag = if crate::harness_options::reads_show_tag() {
        format!(" tag {}", version_tag(&span.content_digest))
    } else {
        String::new()
    };
    let mut shown = format!("{}{tag}\n{}", hit.listed(), span.text);
    if span.last_line < definition.last_line {
        shown.push_str(&format!(
            "\n[cut after line {}; read_file the rest with offset {}]",
            span.last_line,
            span.last_line + 1
        ));
    }
    Ok(shown)
}

fn list(rows: &[String]) -> String {
    let mut text = rows
        .iter()
        .take(MAX_LISTED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    if rows.len() > MAX_LISTED {
        text.push_str(&format!("\n[{} more]", rows.len() - MAX_LISTED));
    }
    text
}

pub fn lookup(symbol: &str, args: &Value, ctx: &ToolContext) -> ToolResult {
    if symbol.contains('<') {
        return ToolResult::error("Leave generic arguments out of symbol: Type::name");
    }
    let Some((qualifiers, name)) = split_symbol(symbol) else {
        return ToolResult::error("symbol must be a name or a qualified name such as Type::name");
    };
    let root = match args["path"].as_str().filter(|path| !path.is_empty()) {
        Some(path) => match crate::read_file::resolve_in_workspace(path, &ctx.workspace_root) {
            Ok(path) => path,
            Err(error) => return ToolResult::error(error),
        },
        None => ctx.workspace_root.clone(),
    };
    if let Err(error) = crate::read_file::enforce_path_deny(ctx, &root, PathAccess::Read) {
        return ToolResult::error(error);
    }
    if !root.exists() {
        return ToolResult::error(format!("Path not found: {}", root.display()));
    }

    // The project's own code answers first. Vendored code is read when the path is in it, or when
    // the project's own defines no such name.
    let asked_for_vendored = root
        .strip_prefix(&ctx.workspace_root)
        .is_ok_and(crate::search::in_vendored);
    let mut found = scan(ctx, &root, &qualifiers, name, asked_for_vendored);
    if found.hits.is_empty() && found.left_out && found.stopped.is_none() {
        found = scan(ctx, &root, &qualifiers, name, true);
    }
    let scan = found;
    let mut text = if scan.hits.is_empty() {
        let mut text = format!(
            "No definition of `{symbol}` in {} file(s) ({LANGUAGES}). A content search with pattern covers other languages and uses of the name.",
            scan.files
        );
        if !scan.elsewhere.is_empty() {
            text.push_str(&format!(
                "\nDefinitions of `{name}` elsewhere:\n{}",
                list(&scan.elsewhere)
            ));
        }
        text
    } else {
        let lines: usize = scan.hits.iter().map(|hit| hit.definition.lines()).sum();
        let few = scan.hits.len() <= MAX_SHOWN_DEFINITIONS && lines <= MAX_SHOWN_LINES_TOGETHER;
        if scan.hits.len() == 1 || few {
            let mut shown = Vec::with_capacity(scan.hits.len());
            for hit in &scan.hits {
                match show(ctx, hit) {
                    Ok(text) => shown.push(text),
                    Err(error) => return ToolResult::error(error),
                }
            }
            shown.join("\n\n")
        } else {
            let rows: Vec<String> = scan.hits.iter().map(Hit::listed).collect();
            format!(
                "{} definitions of `{symbol}`; qualify the name or give a path to get one with its body:\n{}",
                rows.len(),
                list(&rows)
            )
        }
    };
    if scan.left_out && !scan.hits.is_empty() && !asked_for_vendored {
        text.push('\n');
        text.push_str(crate::search::VENDORED_LEFT_OUT);
    }
    if let Some(reason) = scan.stopped {
        text.push_str(&format!("\n[lookup incomplete: {reason}]"));
    }
    ToolResult::ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_options::test_switches::force;
    use crate::search::SearchTool;
    use crate::tool_trait::Tool;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use serde_json::json;
    use tempfile::tempdir;

    const RUST: &str = "struct Parser;\n\nimpl Parser {\n    fn next(&self) -> u8 {\n        1\n    }\n}\n\nimpl Iterator for Lexer<'_> {\n    fn next(&mut self) -> Option<u8> {\n        None\n    }\n}\n\nfn alone() {}\n";

    fn ctx(root: &Path) -> ToolContext {
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
    }

    fn spans(lang: Lang, source: &str, name: &str) -> Vec<(String, usize, usize)> {
        definitions(lang, source, name)
            .into_iter()
            .map(|d| (d.label(), d.first_line, d.last_line))
            .collect()
    }

    fn row(label: &str, first: usize, last: usize) -> (String, usize, usize) {
        (label.to_string(), first, last)
    }

    #[test]
    fn a_symbol_is_split_at_every_usual_separator() {
        assert_eq!(split_symbol("next"), Some((vec![], "next")));
        assert_eq!(
            split_symbol("crate::hir::Parser::next()"),
            Some((vec!["hir", "Parser"], "next"))
        );
        assert_eq!(split_symbol("Parser.next"), Some((vec!["Parser"], "next")));
        assert_eq!(split_symbol("::"), None);
    }

    #[test]
    fn rust_methods_carry_their_type() {
        assert_eq!(
            spans(Lang::Rust, RUST, "next"),
            vec![row("fn Parser::next", 4, 6), row("fn Lexer::next", 10, 12)]
        );
        assert_eq!(
            spans(Lang::Rust, RUST, "Parser"),
            vec![row("struct Parser", 1, 1)]
        );
    }

    #[test]
    fn siblings_of_broken_code_keep_exact_spans() {
        let source = "fn before() {\n    1;\n}\n\nfn broken( {\n\nfn after() {\n    2;\n}\n";
        assert_eq!(
            spans(Lang::Rust, source, "before"),
            vec![row("fn before", 1, 3)]
        );
    }

    #[test]
    fn the_other_languages_are_covered() {
        let python = "class A:\n    def run(self):\n        return 1\n\n\ndef run():\n    pass\n";
        assert_eq!(
            spans(Lang::Python, python, "run"),
            vec![row("def A::run", 2, 3), row("def run", 6, 7)]
        );
        let go = "package p\n\ntype T struct{}\n\nfunc (t *T) Run() int {\n\treturn 1\n}\n";
        assert_eq!(spans(Lang::Go, go, "Run"), vec![row("func T::Run", 5, 7)]);
        let script = "class A {\n  run() {\n    return 1;\n  }\n}\nconst go = () => {\n  1;\n};\n";
        assert_eq!(
            spans(Lang::JavaScript, script, "run"),
            vec![row("method A::run", 2, 4)]
        );
        assert_eq!(
            spans(Lang::JavaScript, script, "go"),
            vec![row("function go", 6, 8)]
        );
        let typed = "interface Shape {\n  area(): number;\n}\n";
        for lang in [Lang::TypeScript, Lang::Tsx] {
            assert_eq!(
                spans(lang, typed, "Shape"),
                vec![row("interface Shape", 1, 3)]
            );
        }
    }

    #[tokio::test]
    async fn the_projects_own_code_answers_before_a_vendored_copy() {
        let _on = force(&["symbol"]);
        let root = tempdir().expect("root");
        for (file, text) in [
            (
                ".cargo/vendor/aaa/src/lib.rs",
                "pub trait Parser {}\npub fn theirs() {}\n",
            ),
            ("src/lib.rs", "pub struct Parser;\n"),
        ] {
            let path = root.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folders");
            std::fs::write(path, text).expect("file");
        }
        let ask = |args: serde_json::Value| {
            let ctx = ctx(root.path());
            async move { SearchTool.execute(args, &ctx).await.content }
        };
        let own = ask(json!({"symbol": "Parser"})).await;
        assert!(
            own.contains("src/lib.rs") && !own.contains("vendor/aaa"),
            "{own}"
        );
        assert!(own.contains(crate::search::VENDORED_LEFT_OUT), "{own}");
        let only_vendored = ask(json!({"symbol": "theirs"})).await;
        assert!(
            only_vendored.contains(".cargo/vendor/aaa"),
            "{only_vendored}"
        );
        let by_path = ask(json!({"symbol": "Parser", "path": ".cargo/vendor"})).await;
        assert!(by_path.contains(".cargo/vendor/aaa"), "{by_path}");
    }

    #[tokio::test]
    async fn a_qualified_lookup_returns_the_body_and_licenses_an_edit_of_it() {
        let _on = force(&["symbol", "read_plain", "line_edit"]);
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let file = dir.path().join("src/a.rs");
        std::fs::write(&file, RUST).unwrap();
        let ctx = ctx(dir.path());
        for symbol in ["Parser::next", "a::Parser::next"] {
            let result = SearchTool.execute(json!({"symbol": symbol}), &ctx).await;
            let digest = rightkit_crypto::sha256(RUST.as_bytes());
            assert_eq!(
                result.content,
                format!(
                    "src/a.rs:4-6 fn Parser::next tag {}\n4\t    fn next(&self) -> u8 {{\n5\t        1\n6\t    }}",
                    version_tag(&digest)
                )
            );
            assert!(ctx.file_service.has_seen_lines(&file, &digest, 3, 6));
            assert!(!ctx.file_service.has_seen_lines(&file, &digest, 2, 6));
            assert!(ctx.file_service.require_read_receipt(&file).is_err());
        }
    }

    #[tokio::test]
    async fn an_ambiguous_or_unknown_name_is_answered_with_what_exists() {
        let _on = force(&["symbol"]);
        let dir = tempdir().unwrap();
        for index in 0..4 {
            std::fs::write(dir.path().join(format!("f{index}.rs")), RUST).unwrap();
        }
        let ctx = ctx(dir.path());
        let many = SearchTool
            .execute(json!({"symbol": "Parser::next"}), &ctx)
            .await;
        assert!(
            many.content.starts_with("4 definitions"),
            "{}",
            many.content
        );
        assert!(many.content.contains("f3.rs:4-6"), "{}", many.content);
        let narrowed = SearchTool
            .execute(json!({"symbol": "Parser::next", "path": "f2.rs"}), &ctx)
            .await;
        assert!(
            narrowed.content.contains("fn next(&self)"),
            "{}",
            narrowed.content
        );
        let wrong = SearchTool
            .execute(json!({"symbol": "Nope::alone"}), &ctx)
            .await;
        assert!(!wrong.is_error);
        assert!(wrong.content.contains("elsewhere"), "{}", wrong.content);
        let escape = SearchTool
            .execute(json!({"symbol": "alone", "path": "../"}), &ctx)
            .await;
        assert!(escape.is_error, "{}", escape.content);
    }

    #[tokio::test]
    async fn content_search_still_works_and_the_schema_only_grows_with_the_switch() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), RUST).unwrap();
        assert!(SearchTool.input_schema()["properties"]["symbol"].is_null());
        let _on = force(&["symbol"]);
        assert!(SearchTool.input_schema()["properties"]["symbol"].is_object());
        let result = SearchTool
            .execute(json!({"pattern": "fn alone"}), &ctx(dir.path()))
            .await;
        assert!(result.content.contains("fn alone"), "{}", result.content);
    }
}
