//! Receiver and import binding for Swift, then Kotlin (Blueprint work order 07.4).
//!
//! `resolver_order` binds Rust, TypeScript and Python. This module gives Swift and Kotlin the
//! same rank 4 steps, reusing its `Candidate`, `Reference`, `Resolution` and `Step` types: a
//! name bound through an import, a known receiver type, `self` or `this`, or a type-qualified
//! path. Facts come from one pass over the file's lines. A name bound to two different types in
//! one file is dropped rather than guessed. A reference no step binds stays unbound for the
//! heuristic ranks; nothing here claims rank 5.
//!
//! Rank 4 precision and recall for Swift on the Mac notch code are scored with
//! `edge_metrics`; the numbers need a run.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::resolver_order::{Candidate, Reference, Resolution, Step};

/// A language bound here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindLanguage {
    Swift,
    Kotlin,
}

impl BindLanguage {
    pub fn from_path(path: &str) -> Option<Self> {
        match path.rsplit('.').next()? {
            "swift" => Some(Self::Swift),
            "kt" | "kts" => Some(Self::Kotlin),
            _ => None,
        }
    }

    fn receiver_token(self) -> &'static str {
        match self {
            Self::Swift => "self",
            Self::Kotlin => "this",
        }
    }
}

/// One import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBinding {
    /// The name the file uses for it.
    pub local: String,
    /// The qualified name imported: `a.b.C`, `a.b.foo`, `a.b` for a wildcard or a Swift module.
    pub target: String,
    /// Brings in everything under `target` (a Kotlin `.*` import, a Swift module import).
    pub wildcard: bool,
}

/// What one file says about its names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileFacts {
    /// The Kotlin package or the Swift module the file belongs to.
    pub unit: Option<String>,
    pub imports: Vec<ImportBinding>,
    /// Binding name to the type it is annotated with or constructed from. A name seen with two
    /// types is absent.
    pub receiver_types: BTreeMap<String, String>,
}

static SWIFT_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*(?:@\w+\s+)*import\s+(?:(?:typealias|struct|class|enum|protocol|let|var|func)\s+)?([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)",
    )
    .expect("swift import pattern")
});
static SWIFT_KINDED_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:@\w+\s+)*import\s+(?:typealias|struct|class|enum|protocol|let|var|func)\s")
        .expect("swift kinded import pattern")
});
static KOTLIN_PACKAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*package\s+([\w.]+)").expect("kotlin package pattern"));
static KOTLIN_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*import\s+([\w.]+?)(\.\*)?(?:\s+as\s+(\w+))?\s*;?\s*$")
        .expect("kotlin import pattern")
});
static SWIFT_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:let|var)\s+([a-z_]\w*)\s*:\s*([A-Z]\w*)").expect("swift declaration pattern")
});
static SWIFT_PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[(,]\s*(?:[A-Za-z_]\w*\s+)?([a-z_]\w*)\s*:\s*(?:inout\s+)?([A-Z]\w*)")
        .expect("swift parameter pattern")
});
static SWIFT_INIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:let|var)\s+([a-z_]\w*)\s*=\s*([A-Z]\w*)\s*\(").expect("swift init pattern")
});
static KOTLIN_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:val|var)\s+([a-z_]\w*)\s*:\s*([A-Z]\w*)").expect("kotlin declaration pattern")
});
static KOTLIN_PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[(,]\s*(?:(?:val|var|vararg)\s+)?([a-z_]\w*)\s*:\s*([A-Z]\w*)")
        .expect("kotlin parameter pattern")
});
static KOTLIN_INIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:val|var)\s+([a-z_]\w*)\s*=\s*([A-Z]\w*)\s*\(").expect("kotlin init pattern")
});

/// The Swift module a path belongs to, from a SwiftPM layout (`Sources/<Module>/...` or
/// `Tests/<Module>/...`).
pub fn swift_module_of_path(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let at = parts
        .iter()
        .position(|part| *part == "Sources" || *part == "Tests")?;
    let module = parts.get(at + 1)?;
    (parts.len() > at + 2).then(|| (*module).to_owned())
}

fn note(types: &mut BTreeMap<String, Option<String>>, name: &str, type_name: &str) {
    match types.get(name) {
        None => {
            types.insert(name.to_owned(), Some(type_name.to_owned()));
        }
        Some(Some(held)) if held == type_name => {}
        Some(_) => {
            types.insert(name.to_owned(), None);
        }
    }
}

/// Read a file's imports, package or module, and receiver types.
pub fn extract_facts(language: BindLanguage, path: &str, text: &str) -> FileFacts {
    let mut facts = FileFacts::default();
    let mut types: BTreeMap<String, Option<String>> = BTreeMap::new();
    if language == BindLanguage::Swift {
        facts.unit = swift_module_of_path(path);
    }
    let patterns: [&Regex; 3] = match language {
        BindLanguage::Swift => [&*SWIFT_DECL, &*SWIFT_PARAM, &*SWIFT_INIT],
        BindLanguage::Kotlin => [&*KOTLIN_DECL, &*KOTLIN_PARAM, &*KOTLIN_INIT],
    };
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or_default();
        match language {
            BindLanguage::Swift => {
                if let Some(captures) = SWIFT_IMPORT.captures(line) {
                    let target = captures[1].to_owned();
                    let kinded = SWIFT_KINDED_IMPORT.is_match(line);
                    let local = target.rsplit('.').next().unwrap_or(&target).to_owned();
                    facts.imports.push(ImportBinding {
                        local,
                        target,
                        wildcard: !kinded,
                    });
                    continue;
                }
            }
            BindLanguage::Kotlin => {
                if let Some(captures) = KOTLIN_PACKAGE.captures(line) {
                    facts.unit = Some(captures[1].to_owned());
                    continue;
                }
                if let Some(captures) = KOTLIN_IMPORT.captures(line) {
                    let target = captures[1].to_owned();
                    let wildcard = captures.get(2).is_some();
                    let local = captures
                        .get(3)
                        .map(|alias| alias.as_str().to_owned())
                        .unwrap_or_else(|| target.rsplit('.').next().unwrap_or(&target).to_owned());
                    facts.imports.push(ImportBinding {
                        local,
                        target,
                        wildcard,
                    });
                    continue;
                }
            }
        }
        for pattern in patterns {
            for captures in pattern.captures_iter(line) {
                note(&mut types, &captures[1], &captures[2]);
            }
        }
    }
    facts.receiver_types = types
        .into_iter()
        .filter_map(|(name, type_name)| type_name.map(|type_name| (name, type_name)))
        .collect();
    facts
}

/// The package or module a definition's file belongs to, by path.
pub type Units = BTreeMap<String, String>;

fn first_segment(qualifier: &str) -> &str {
    qualifier
        .split('.')
        .find(|part| !part.is_empty())
        .unwrap_or(qualifier)
}

/// True when the definition's file is in the reference file's own unit, or an import brings it
/// in: a Kotlin import of its qualified name or a wildcard of its package, or a Swift import of
/// its module.
fn visible(
    language: BindLanguage,
    facts: &FileFacts,
    units: &Units,
    candidate: &Candidate,
) -> bool {
    let unit = units.get(&candidate.path);
    if unit.is_some() && unit == facts.unit.as_ref() {
        return true;
    }
    let Some(unit) = unit else {
        return false;
    };
    facts.imports.iter().any(|import| match language {
        BindLanguage::Swift => {
            import.target == *unit || import.target.starts_with(&format!("{unit}."))
        }
        BindLanguage::Kotlin => {
            let own = match &candidate.container {
                Some(container) => format!("{unit}.{container}"),
                None => format!("{unit}.{}", candidate.name),
            };
            import.target == own || (import.wildcard && import.target == *unit)
        }
    })
}

fn unique(named: &[&Candidate], step: Step) -> Option<Resolution> {
    match named {
        [only] => Some(Resolution {
            target: Some(only.id.clone()),
            step: Some(step),
            rank: step.rank(),
            candidates: vec![only.id.clone()],
        }),
        _ => None,
    }
}

/// Bind `reference` through rank 4 steps for Swift or Kotlin. `units` maps each definition's
/// file to its package or module. Returns an unbound resolution when no step applies uniquely.
pub fn bind(
    language: BindLanguage,
    reference: &Reference,
    facts: &FileFacts,
    units: &Units,
    definitions: &[Candidate],
) -> Resolution {
    let named: Vec<&Candidate> = definitions
        .iter()
        .filter(|candidate| candidate.name == reference.name)
        .collect();
    let members_of = |type_name: &str| -> Vec<&Candidate> {
        named
            .iter()
            .copied()
            .filter(|candidate| candidate.container.as_deref() == Some(type_name))
            .collect()
    };
    if let Some(qualifier) = reference.qualifier.as_deref() {
        let head = first_segment(qualifier);
        // 1. `self` or `this`: the enclosing type's member.
        if head == language.receiver_token() {
            if let Some(type_name) = reference.enclosing_container.as_deref() {
                if let Some(found) = unique(&members_of(type_name), Step::ReceiverType) {
                    return found;
                }
            }
        }
        // 2. A binding whose type the file states.
        if let Some(type_name) = facts.receiver_types.get(head) {
            let members: Vec<&Candidate> = members_of(type_name)
                .into_iter()
                .filter(|candidate| visible(language, facts, units, candidate))
                .collect();
            if let Some(found) = unique(&members, Step::ReceiverType) {
                return found;
            }
        }
        // 3. A type-qualified path: `Type.member`, with the type in scope.
        if head.starts_with(char::is_uppercase) {
            let members: Vec<&Candidate> = members_of(head)
                .into_iter()
                .filter(|candidate| visible(language, facts, units, candidate))
                .collect();
            if let Some(found) = unique(&members, Step::QualifiedPath) {
                return found;
            }
        }
    } else {
        // 4. An unqualified name: a member of the enclosing type, then a free definition the
        // file's unit or an import brings in.
        if let Some(type_name) = reference.enclosing_container.as_deref() {
            if let Some(found) = unique(&members_of(type_name), Step::ReceiverType) {
                return found;
            }
        }
        let free: Vec<&Candidate> = named
            .iter()
            .copied()
            .filter(|candidate| candidate.container.is_none())
            .filter(|candidate| visible(language, facts, units, candidate))
            .collect();
        if let Some(found) = unique(&free, Step::ImportAlias) {
            return found;
        }
    }
    Resolution {
        target: None,
        step: None,
        rank: 0,
        candidates: named.iter().map(|candidate| candidate.id.clone()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, path: &str, name: &str, container: Option<&str>) -> Candidate {
        Candidate {
            id: id.into(),
            path: path.into(),
            name: name.into(),
            exported: true,
            container: container.map(str::to_owned),
        }
    }

    #[test]
    fn swift_receiver_types_bind_and_conflicts_drop() {
        let text = "import Foundation\nfinal class A {\n  let store: Store\n  func f(cache: Cache) {}\n  func g() { let cache = Other() }\n}\n";
        let facts = extract_facts(BindLanguage::Swift, "Sources/App/A.swift", text);
        assert_eq!(facts.unit.as_deref(), Some("App"));
        assert_eq!(
            facts.receiver_types.get("store").map(String::as_str),
            Some("Store")
        );
        assert!(!facts.receiver_types.contains_key("cache"));
        assert_eq!(facts.imports[0].target, "Foundation");

        let units: Units = [("Sources/App/Store.swift".to_owned(), "App".to_owned())].into();
        let definitions = vec![
            candidate("s1", "Sources/App/Store.swift", "save", Some("Store")),
            candidate("s2", "Sources/App/Other.swift", "save", Some("Other")),
        ];
        let reference = Reference {
            from_path: "Sources/App/A.swift".into(),
            name: "save".into(),
            qualifier: Some("store".into()),
            enclosing_container: Some("A".into()),
        };
        let found = bind(
            BindLanguage::Swift,
            &reference,
            &facts,
            &units,
            &definitions,
        );
        assert_eq!(found.target.as_deref(), Some("s1"));
        assert_eq!(found.rank, 4);
    }

    #[test]
    fn kotlin_imports_bind_a_free_function_and_this_binds_a_member() {
        let text = "package app.ui\nimport app.util.format\nimport app.util.Clock as C\nclass Screen {\n  fun draw() { format(1); this.tick() }\n}\n";
        let facts = extract_facts(BindLanguage::Kotlin, "Screen.kt", text);
        assert_eq!(facts.unit.as_deref(), Some("app.ui"));
        assert_eq!(facts.imports[1].local, "C");

        let units: Units = [
            ("util/Format.kt".to_owned(), "app.util".to_owned()),
            ("other/Format.kt".to_owned(), "app.other".to_owned()),
        ]
        .into();
        let definitions = vec![
            candidate("f1", "util/Format.kt", "format", None),
            candidate("f2", "other/Format.kt", "format", None),
            candidate("t1", "Screen.kt", "tick", Some("Screen")),
        ];
        let free = Reference {
            from_path: "Screen.kt".into(),
            name: "format".into(),
            qualifier: None,
            enclosing_container: Some("Screen".into()),
        };
        let found = bind(BindLanguage::Kotlin, &free, &facts, &units, &definitions);
        assert_eq!(found.target.as_deref(), Some("f1"));
        let member = Reference {
            name: "tick".into(),
            qualifier: Some("this".into()),
            ..free
        };
        let found = bind(BindLanguage::Kotlin, &member, &facts, &units, &definitions);
        assert_eq!(found.target.as_deref(), Some("t1"));
    }
}
