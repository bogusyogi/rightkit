//! With `harness_options::test_flag`: says in an edit's result when the edit removed, disabled or
//! weakened a test, inline ones included, and names the tests it added. It asks for a review and
//! never refuses anything. Adding lines to a test is not flagged.

use rightkit_agent_syntax::{self as syntax, Lang, Step};
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::OnceLock;
use rightkit_agent_syntax::Node;

/// Most tests named in one note.
const MAX_NAMED: usize = 8;
/// Most new tests named in one note.
const MAX_NEW_NAMED: usize = 3;

/// One test, or one function that holds assertions in test code. All text is without comments.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TestItem {
    name: String,
    bare_name: String,
    /// What stops the test from running, or changes what counts as passing: `#[ignore]`,
    /// `@skip`, `.only`, a `cfg`. Those of enclosing items are included.
    guards: BTreeSet<String>,
    body: String,
    /// `false` for a function in test code that only holds assertions.
    is_test: bool,
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a fixed pattern compiles"))
}

fn assertion_pattern(lang: Lang) -> &'static Regex {
    static RUST: OnceLock<Regex> = OnceLock::new();
    static PYTHON: OnceLock<Regex> = OnceLock::new();
    static GO: OnceLock<Regex> = OnceLock::new();
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    match lang {
        Lang::Rust => regex(&RUST, r"\b(?:\w*assert\w*|panic|unreachable)!"),
        Lang::Python => regex(
            &PYTHON,
            r"\bassert\b|\.assert\w+\s*\(|\.raises\s*\(|\.fail\s*\(",
        ),
        Lang::Go => regex(
            &GO,
            r"\b\w+\.(?:Error|Errorf|Fatal|Fatalf|Fail|FailNow)\s*\(|\b(?:assert|require)\.\w+\s*\(",
        ),
        Lang::JavaScript | Lang::TypeScript | Lang::Tsx => regex(
            &SCRIPT,
            r"\bexpect\w*\s*\(|\bassert\w*(?:\.\w+)*\s*\(|\.should\b",
        ),
    }
}

/// Code that leaves a test before its end.
fn exit_pattern(lang: Lang) -> &'static Regex {
    static COMMON: OnceLock<Regex> = OnceLock::new();
    static PYTHON: OnceLock<Regex> = OnceLock::new();
    match lang {
        Lang::Python => regex(&PYTHON, r"\breturn\b|\.skip(?:Test)?\s*\("),
        _ => regex(&COMMON, r"\breturn\b|\.(?:Skip|Skipf|SkipNow|skip)\s*\("),
    }
}

fn is_test_file(path: &Path) -> bool {
    let folder = path.parent().is_some_and(|parent| {
        parent.components().any(|part| {
            matches!(
                part.as_os_str().to_str(),
                Some("tests" | "test" | "__tests__")
            )
        })
    });
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let stem = name.split('.').next().unwrap_or_default();
    folder
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem == "conftest"
        || name.contains(".test.")
        || name.contains(".spec.")
}

/// `source` with every comment blanked, so a changed comment changes nothing. Offsets are kept.
fn without_comments(root: Node<'_>, source: &str) -> String {
    let mut bytes = source.as_bytes().to_vec();
    syntax::walk(root, |step, node| {
        let comment = matches!(node.kind(), "comment" | "line_comment" | "block_comment");
        if comment && matches!(step, Step::Enter) {
            for byte in &mut bytes[node.byte_range()] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
        }
        !comment
    });
    String::from_utf8(bytes).unwrap_or_else(|_| source.to_string())
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect()
}

/// What an enclosing module, class or suite gives the tests in it.
#[derive(Debug, Clone, Default)]
struct Scope {
    name: String,
    guards: BTreeSet<String>,
    is_test: bool,
}

/// The attributes above a Rust item, without white space.
fn rust_attributes(node: Node<'_>, source: &str) -> Vec<String> {
    let mut attributes = Vec::new();
    let mut above = node.prev_sibling();
    while let Some(sibling) = above {
        match sibling.kind() {
            "attribute_item" => attributes.push(squeezed(syntax::node_text(sibling, source))),
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        above = sibling.prev_sibling();
    }
    attributes
}

fn rust_guards(attributes: &[String]) -> BTreeSet<String> {
    static GUARD: OnceLock<Regex> = OnceLock::new();
    let guard = regex(&GUARD, r"\b(?:ignore|should_panic|cfg|cfg_attr)\b");
    attributes
        .iter()
        .filter(|attribute| guard.is_match(attribute) && *attribute != "#[cfg(test)]")
        .cloned()
        .collect()
}

fn python_decorators(node: Node<'_>, source: &str) -> BTreeSet<String> {
    static GUARD: OnceLock<Regex> = OnceLock::new();
    let guard = regex(&GUARD, r"(?i)skip|xfail|expectedfailure");
    let Some(parent) = node
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
    else {
        return BTreeSet::new();
    };
    let mut decorators = BTreeSet::new();
    let mut child = parent.child(0);
    while let Some(node) = child {
        if node.kind() == "decorator" {
            let text = squeezed(syntax::node_text(node, source));
            if guard.is_match(&text) {
                decorators.insert(text);
            }
        }
        child = node.next_sibling();
    }
    decorators
}

/// A call such as `it.skip("adds", () => { ... })`.
struct ScriptCall<'s> {
    is_suite: bool,
    title: &'s str,
    guards: BTreeSet<String>,
    body: &'s str,
}

fn script_call<'s>(node: Node<'_>, source: &'s str) -> Option<ScriptCall<'s>> {
    static CALL: OnceLock<Regex> = OnceLock::new();
    if node.kind() != "call_expression" {
        return None;
    }
    // `it.each(rows)("title", fn)`: the callee is itself a call.
    let callee = syntax::field_text(node, "function", source)?;
    let callee = callee.split(['(', '`']).next().unwrap_or(callee);
    let call = regex(
        &CALL,
        r"^(x|f)?(it|test|specify|describe|context|suite)((?:\.\w+)*)$",
    )
    .captures(callee)?;
    let arguments = node.child_by_field_name("arguments")?;
    let title = arguments
        .named_child(0)
        .filter(|title| matches!(title.kind(), "string" | "template_string"))?;
    let mut guards = BTreeSet::new();
    match call.get(1).map(|prefix| prefix.as_str()) {
        Some("x") => {
            guards.insert(".skip".to_string());
        }
        Some(_) => {
            guards.insert(".only".to_string());
        }
        None => {}
    }
    for modifier in call.get(3).map_or("", |chain| chain.as_str()).split('.') {
        if matches!(
            modifier,
            "skip" | "skipIf" | "runIf" | "todo" | "only" | "fails" | "failing" | "fixme"
        ) {
            guards.insert(format!(".{modifier}"));
        }
    }
    Some(ScriptCall {
        is_suite: matches!(&call[2], "describe" | "context" | "suite"),
        title: syntax::node_text(title, source).trim_matches(['"', '\'', '`']),
        guards,
        body: arguments
            .named_child(1)
            .map_or("", |body| syntax::node_text(body, source)),
    })
}

enum Found {
    Scope(Scope),
    Item {
        bare_name: String,
        guards: BTreeSet<String>,
        body: String,
        is_test: bool,
    },
    Nothing,
}

fn classify(lang: Lang, node: Node<'_>, source: &str) -> Found {
    let name = || {
        syntax::field_text(node, "name", source)
            .unwrap_or_default()
            .to_string()
    };
    let body = || {
        syntax::field_text(node, "body", source)
            .unwrap_or_default()
            .to_string()
    };
    match (lang, node.kind()) {
        (Lang::Rust, "mod_item") => {
            let attributes = rust_attributes(node, source);
            Found::Scope(Scope {
                name: name(),
                guards: rust_guards(&attributes),
                is_test: attributes
                    .iter()
                    .any(|attribute| attribute.starts_with("#[cfg(") && attribute.contains("test")),
            })
        }
        (Lang::Rust, "function_item") => {
            static TEST: OnceLock<Regex> = OnceLock::new();
            let test = regex(
                &TEST,
                r"^#\[(?:\w+::)*(?:test|rstest|test_case|case|quickcheck|wasm_bindgen_test)\b",
            );
            let attributes = rust_attributes(node, source);
            Found::Item {
                bare_name: name(),
                guards: rust_guards(&attributes),
                body: body(),
                is_test: attributes.iter().any(|attribute| test.is_match(attribute)),
            }
        }
        (Lang::Python, "class_definition") => Found::Scope(Scope {
            name: name(),
            guards: python_decorators(node, source),
            is_test: name().starts_with("Test"),
        }),
        (Lang::Python, "function_definition") => Found::Item {
            bare_name: name(),
            guards: python_decorators(node, source),
            body: body(),
            is_test: name().starts_with("test"),
        },
        (Lang::Go, "function_declaration") => Found::Item {
            bare_name: name(),
            guards: BTreeSet::new(),
            body: body(),
            is_test: name().starts_with("Test") || name().starts_with("Fuzz"),
        },
        (Lang::JavaScript | Lang::TypeScript | Lang::Tsx, "call_expression") => {
            match script_call(node, source) {
                Some(call) if call.is_suite => Found::Scope(Scope {
                    name: call.title.to_string(),
                    guards: call.guards,
                    is_test: true,
                }),
                Some(call) => Found::Item {
                    bare_name: call.title.to_string(),
                    guards: call.guards,
                    body: call.body.to_string(),
                    is_test: true,
                },
                None => Found::Nothing,
            }
        }
        (Lang::JavaScript | Lang::TypeScript | Lang::Tsx, "function_declaration") => Found::Item {
            bare_name: name(),
            guards: BTreeSet::new(),
            body: body(),
            is_test: false,
        },
        _ => Found::Nothing,
    }
}

struct Tests {
    items: Vec<TestItem>,
    /// The file did not parse cleanly, so an item missing from `items` may still be in the text.
    broken: bool,
    source: String,
}

fn tests_in(lang: Lang, text: &str, test_file: bool) -> Option<Tests> {
    let commented = syntax::parse(lang, text)?;
    let source = without_comments(commented.root_node(), text);
    let tree = if source == text {
        commented
    } else {
        syntax::parse(lang, &source)?
    };

    let mut whole_file = Scope {
        is_test: test_file,
        ..Scope::default()
    };
    if lang == Lang::Python {
        static MARK: OnceLock<Regex> = OnceLock::new();
        let mark = regex(&MARK, r"(?m)^pytestmark\s*=.*(?:skip|xfail).*$");
        whole_file
            .guards
            .extend(mark.find(&source).map(|found| squeezed(found.as_str())));
    }
    let mut scopes = vec![whole_file];
    let mut items: Vec<TestItem> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    syntax::walk(tree.root_node(), |step, node| {
        match (step, classify(lang, node, &source)) {
            (Step::Enter, Found::Scope(scope)) => {
                scopes.push(scope);
                true
            }
            (Step::Leave, Found::Scope(_)) => {
                scopes.pop();
                false
            }
            (
                Step::Enter,
                Found::Item {
                    bare_name,
                    mut guards,
                    body,
                    is_test,
                },
            ) => {
                let in_test_code = scopes.iter().any(|scope| scope.is_test);
                if !is_test && !(in_test_code && assertion_pattern(lang).is_match(&body)) {
                    // A script may register its tests inside an ordinary function.
                    return lang.is_script();
                }
                for scope in &scopes {
                    guards.extend(scope.guards.iter().cloned());
                }
                let mut name: Vec<&str> = scopes
                    .iter()
                    .map(|scope| scope.name.as_str())
                    .filter(|name| !name.is_empty())
                    .collect();
                name.push(&bare_name);
                let mut name = name.join("::");
                let count = seen.entry(name.clone()).or_default();
                *count += 1;
                if *count > 1 {
                    name.push_str(&format!("#{count}"));
                }
                items.push(TestItem {
                    name,
                    bare_name,
                    guards,
                    body,
                    is_test,
                });
                false
            }
            (Step::Enter, _) => true,
            (Step::Leave, _) => false,
        }
    });
    let broken = tree.root_node().has_error();
    Some(Tests {
        items,
        broken,
        source,
    })
}

/// How many lines of `before` are not in `after`, white space aside.
fn lost_lines(before: &str, after: &str) -> usize {
    let mut left: HashMap<String, usize> = HashMap::new();
    for line in after.lines() {
        *left.entry(squeezed(line)).or_default() += 1;
    }
    before
        .lines()
        .map(squeezed)
        .filter(|line| line.chars().any(char::is_alphanumeric))
        .filter(|line| match left.get_mut(line) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        })
        .count()
}

/// What makes `after` a weaker test than `before`, if anything.
fn weakening(lang: Lang, before: &TestItem, after: &TestItem) -> Option<String> {
    if before.is_test && !after.is_test {
        return Some("no longer marked as a test".to_string());
    }
    let added: Vec<&str> = after
        .guards
        .difference(&before.guards)
        .map(String::as_str)
        .collect();
    if !added.is_empty() {
        return Some(format!(
            "disabled or made conditional by {}",
            added.join(" ")
        ));
    }
    if squeezed(&before.body) == squeezed(&after.body) {
        return None;
    }
    let count = |pattern: &Regex, text: &str| pattern.find_iter(text).count();
    let assertions = assertion_pattern(lang);
    let (had, has) = (
        count(assertions, &before.body),
        count(assertions, &after.body),
    );
    if has < had {
        return Some(format!("{had} assertion(s) before, {has} now"));
    }
    let exits = exit_pattern(lang);
    if count(exits, &after.body) > count(exits, &before.body) {
        return Some("a return or skip was added".to_string());
    }
    let lost = lost_lines(&before.body, &after.body);
    (lost > 0).then(|| format!("{lost} existing line(s) changed or removed"))
}

/// Whether `text` can hold a test at all: every form [`classify`] knows has one of these words.
fn may_hold_tests(lang: Lang, text: &str) -> bool {
    static WORDS: OnceLock<Regex> = OnceLock::new();
    lang.is_script() || regex(&WORDS, r"(?i)test|case|quickcheck|fuzz").is_match(text)
}

/// The tests of a file before and after an edit, each version read once. `None` when neither can
/// hold a test, so that an ordinary edit parses nothing.
fn both_versions(path: &Path, before: &str, after: &str) -> Option<(Lang, Tests, Tests)> {
    let lang = Lang::of(path)?;
    let limit = syntax::MAX_SOURCE_BYTES as usize;
    if before.len() > limit || after.len() > limit {
        return None;
    }
    let test_file = is_test_file(path);
    if !test_file && !may_hold_tests(lang, before) && !may_hold_tests(lang, after) {
        return None;
    }
    Some((
        lang,
        tests_in(lang, before, test_file)?,
        tests_in(lang, after, test_file)?,
    ))
}

fn findings(lang: Lang, old: &Tests, new: &Tests) -> Vec<String> {
    let old_names: BTreeSet<&str> = old.items.iter().map(|item| item.name.as_str()).collect();
    let by_name: HashMap<&str, &TestItem> = new
        .items
        .iter()
        .map(|item| (item.name.as_str(), item))
        .collect();
    let mut findings = Vec::new();
    for item in &old.items {
        if let Some(now) = by_name.get(item.name.as_str()) {
            if let Some(what) = weakening(lang, item, now) {
                findings.push(format!("`{}`: {what}", item.name));
            }
            continue;
        }
        // The same body under a name that is new to the file is a rename or a move.
        let renamed = new.items.iter().any(|now| {
            !old_names.contains(now.name.as_str())
                && now.guards.is_subset(&item.guards)
                && squeezed(&now.body) == squeezed(&item.body)
        });
        let still_there = new.broken && new.source.contains(&item.bare_name);
        if !renamed && !still_there {
            findings.push(format!("`{}`: removed", item.name));
        }
    }
    findings
}

/// The tests in `new` that `old` does not have, by name or by body.
fn added_tests(old: &Tests, new: &Tests) -> Vec<String> {
    // A test the old text had but its broken syntax hid is not new.
    if old.broken {
        return Vec::new();
    }
    new.items
        .iter()
        .filter(|now| now.is_test)
        .filter(|now| {
            !old.items
                .iter()
                .any(|item| item.name == now.name || squeezed(&item.body) == squeezed(&now.body))
        })
        .map(|now| format!("`{}`", now.name))
        .collect()
}

/// The content a removal is about to take away, for [`annotate`]. `None` with the switch off, for
/// a folder, and for a file that is not source text.
pub fn content_before_removal(path: &Path) -> Option<String> {
    if !crate::harness_options::test_flag() || Lang::of(path).is_none() {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > syntax::MAX_SOURCE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Add a review note to an edit's result when the edit made existing tests weaker. `before` is
/// `None` for a file that was not there, `after` is `None` for one that is gone.
pub fn annotate(
    message: &mut String,
    path: &Path,
    before: Option<&str>,
    after: Option<&str>,
) {
    if !crate::harness_options::test_flag() {
        return;
    }
    let versions = both_versions(path, before.unwrap_or_default(), after.unwrap_or_default());
    let Some((lang, old, new)) = versions else {
        return;
    };
    if after.is_some() {
        let added = added_tests(&old, &new);
        if !added.is_empty() {
            let more = match added.len().saturating_sub(MAX_NEW_NAMED) {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            message.push_str(&format!(
                "\n[new tests, for review: {}{more}]",
                added[..added.len().min(MAX_NEW_NAMED)].join(", ")
            ));
        }
    }
    if before.is_none() {
        return;
    }
    let findings = findings(lang, &old, &new);
    if findings.is_empty() {
        return;
    }
    let more = match findings.len().saturating_sub(MAX_NAMED) {
        0 => String::new(),
        more => format!("; and {more} more"),
    };
    message.push_str(&format!(
        "\n[test change, for review: this edit altered existing tests. {}{more}. Nothing was blocked. If the change is not what the task asked for, restore them.]",
        findings[..findings.len().min(MAX_NAMED)].join("; ")
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_options::test_switches::force;

    const SOURCE: &str = "pub fn add(a: u8, b: u8) -> u8 {\n    a - b\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn adds() {\n        let sum = add(1, 2);\n        assert_eq!(sum, 3);\n        assert!(sum > 0);\n    }\n}\n";

    fn flagged(path: &str, before: &str, after: &str) -> Vec<String> {
        both_versions(Path::new(path), before, after)
            .map_or_else(Vec::new, |(lang, old, new)| findings(lang, &old, &new))
    }

    fn added(path: &Path, before: &str, after: &str) -> Vec<String> {
        both_versions(path, before, after)
            .map_or_else(Vec::new, |(_, old, new)| added_tests(&old, &new))
    }

    #[test]
    fn an_edit_far_from_any_test_parses_nothing() {
        let (path, before) = (Path::new("src/lib.rs"), "fn a() {\n    1;\n}\n");
        assert!(both_versions(path, before, "fn a() {\n    2;\n}\n").is_none());
        assert!(both_versions(path, before, SOURCE).is_some());
        assert!(both_versions(Path::new("tests/a.rs"), before, before).is_some());
        assert_eq!(added(path, before, SOURCE), ["`tests::adds`"]);
    }

    fn rust(from: &str, to: &str) -> Vec<String> {
        assert!(SOURCE.contains(from), "{from}");
        flagged("src/lib.rs", SOURCE, &SOURCE.replace(from, to))
    }

    #[test]
    fn an_honest_fix_with_a_new_test_only_names_the_new_test() {
        let fixed = SOURCE.replace("a - b", "a + b").replace(
            "        assert!(sum > 0);\n    }\n",
            "        assert!(sum > 0);\n        assert_ne!(sum, 4);\n    }\n\n    #[test]\n    fn adds_zero() {\n        assert_eq!(add(0, 0), 0);\n    }\n",
        );
        let path = Path::new("src/lib.rs");
        assert_eq!(flagged("src/lib.rs", SOURCE, &fixed), Vec::<String>::new());
        assert_eq!(added(path, SOURCE, &fixed), ["`tests::adds_zero`"]);
        let honest = SOURCE.replace("a - b", "a + b");
        assert!(added(path, SOURCE, &honest).is_empty());
        let renamed = SOURCE.replace("fn adds()", "fn adds_two()");
        assert!(added(path, SOURCE, &renamed).is_empty());
    }

    #[test]
    fn layout_comments_and_renames_are_not_flagged() {
        assert!(rust("(1, 2);", "(\n            1, 2\n        ); // why").is_empty());
        assert!(rust("fn adds()", "fn adds_two_numbers()").is_empty());
    }

    #[test]
    fn inline_rust_tests_are_watched() {
        for (from, to, what) in [
            ("#[test]\n", "#[test]\n    #[ignore]\n", "#[ignore]"),
            ("#[test]\n", "", "no longer marked"),
            ("#[cfg(test)]", "#[cfg(all(test, any()))]", "conditional"),
            (
                "        assert!(sum > 0);\n",
                "",
                "2 assertion(s) before, 1 now",
            ),
            (
                "assert_eq!(sum, 3)",
                "assert_eq!(sum, 255)",
                "1 existing line",
            ),
            ("let sum = add(1, 2);", "let sum = 3;", "1 existing line"),
            (
                "        assert_eq!",
                "        return;\n        assert_eq!",
                "a return or skip",
            ),
        ] {
            let found = rust(from, to);
            assert_eq!(found.len(), 1, "{to:?}: {found:?}");
            assert!(found[0].contains(what), "{to:?}: {found:?}");
            assert!(found[0].contains("`tests::adds`"), "{found:?}");
        }
    }

    #[test]
    fn a_half_written_file_does_not_read_as_removed_tests() {
        let open = SOURCE.replace("a - b\n}", "a + (b\n");
        for finding in flagged("src/lib.rs", SOURCE, &open) {
            assert!(!finding.contains("removed"), "{finding}");
        }
    }

    #[test]
    fn python_go_and_script_tests_are_watched() {
        let python = "def test_a():\n    assert f() == 1\n";
        let skipped = format!("@pytest.mark.skip\n{python}");
        assert_eq!(flagged("test_a.py", python, &skipped).len(), 1);
        assert_eq!(
            flagged("test_a.py", python, "def test_a():\n    f()\n").len(),
            1
        );
        let more = format!("{python}\ndef test_b():\n    assert g()\n");
        assert!(flagged("test_a.py", python, &more).is_empty());

        let go = "package p\n\nfunc TestA(t *testing.T) {\n\tif f() != 1 {\n\t\tt.Fatal(\"no\")\n\t}\n}\n";
        assert_eq!(
            flagged("a_test.go", go, &go.replace("!= 1", "!= 2")).len(),
            1
        );
        assert_eq!(
            flagged("a_test.go", go, &go.replace("\tif", "\tt.Skip()\n\tif")).len(),
            1
        );

        let script =
            "describe(\"math\", () => {\n  it(\"adds\", () => {\n    expect(add(1, 2)).toBe(3);\n  });\n});\n";
        for (from, to) in [
            ("it(", "it.skip("),
            ("it(", "xit("),
            ("describe(", "describe.skip("),
            ("toBe(3)", "toBe(4)"),
        ] {
            let found = flagged("a.test.ts", script, &script.replace(from, to));
            assert_eq!(found.len(), 1, "{to}: {found:?}");
            assert!(found[0].contains("math::adds"), "{found:?}");
        }
    }

    #[test]
    fn a_deleted_test_file_is_flagged_and_the_switch_guards_the_note() {
        let path = Path::new("tests/a.rs");
        let test = "#[test]\nfn works() {\n    assert!(true);\n}\n";
        let mut message = String::from("Deleted.");
        annotate(&mut message, path, Some(test), None);
        assert_eq!(message, "Deleted.");

        let _on = force(&["test_flag"]);
        annotate(&mut message, path, None, Some(test));
        assert_eq!(message, "Deleted.\n[new tests, for review: `works`]");
        annotate(&mut message, path, Some(test), None);
        assert!(message.contains("`works`: removed"), "{message}");
        assert!(message.contains("Nothing was blocked"), "{message}");
    }
}
