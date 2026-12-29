//! The resolver order for Rust, TypeScript and Python (Blueprint work order 02.6).
//!
//! Each raw reference is tried in the order below and the step that binds it sets its rank. The
//! functions here are pure: the caller supplies the scope facts and the candidate definitions, so
//! the order is testable without a store. Anything unbound stays in `refs` and is retried when a
//! matching name appears.
//!
//! Rank (the pack's proposal, direction higher = stronger; see pack correction C1 for the
//! inversion against `confidence_tiers`): steps 1 to 4 bind through scope, an import, a known
//! receiver type or a qualified path and are rank 4. Step 5, the only exported definition with
//! that name, is rank 3: it is unique but nothing in the file binds it. Step 6, a name match among
//! a few candidates, is rank 2 and is shown on request only. An unbound reference is rank 0.

use std::collections::{BTreeMap, BTreeSet};

/// A language with a defined resolver order. Others keep the language tables' heuristic ranks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    TypeScript,
    Python,
}

impl Language {
    pub fn from_path(path: &str) -> Option<Self> {
        match path.rsplit('.').next()? {
            "rs" => Some(Self::Rust),
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some(Self::TypeScript),
            "py" => Some(Self::Python),
            _ => None,
        }
    }

    /// The token that names the enclosing type inside a method.
    fn receiver_token(self) -> &'static str {
        match self {
            Self::Rust | Self::Python => "self",
            Self::TypeScript => "this",
        }
    }
}

/// The step that bound a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    LocalScope = 1,
    ImportAlias = 2,
    ReceiverType = 3,
    QualifiedPath = 4,
    OnlyExported = 5,
    NameAmongFew = 6,
}

impl Step {
    pub fn rank(self) -> u8 {
        match self {
            Self::LocalScope | Self::ImportAlias | Self::ReceiverType | Self::QualifiedPath => 4,
            Self::OnlyExported => 3,
            Self::NameAmongFew => 2,
        }
    }
}

/// A candidate definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub path: String,
    pub name: String,
    /// `pub`, `export` or a public Python name.
    pub exported: bool,
    /// The type or module that contains it, when it is a member.
    pub container: Option<String>,
}

/// A raw reference to bind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub from_path: String,
    pub name: String,
    pub qualifier: Option<String>,
    /// Type of the enclosing definition's container, for `self` / `this` receivers.
    pub enclosing_container: Option<String>,
}

/// What the reference's file knows about names.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// Names bound locally: parameters, `let` bindings, local functions.
    pub locals: BTreeMap<String, String>,
    /// Import aliases: the local name to the candidate ids it brings in.
    pub imports: BTreeMap<String, Vec<String>>,
    /// Known receiver types: binding name to the type name it is annotated with.
    pub receiver_types: BTreeMap<String, String>,
}

/// The outcome of binding one reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub target: Option<String>,
    pub step: Option<Step>,
    pub rank: u8,
    /// Candidate ids when the name matched several and none was chosen.
    pub candidates: Vec<String>,
}

impl Resolution {
    fn bound(id: &str, step: Step) -> Self {
        Self {
            target: Some(id.to_owned()),
            step: Some(step),
            rank: step.rank(),
            candidates: vec![id.to_owned()],
        }
    }

    fn unbound(candidates: Vec<String>) -> Self {
        Self {
            target: None,
            step: None,
            rank: 0,
            candidates,
        }
    }
}

/// Most candidates step 6 will bind among.
pub const FEW_CANDIDATES: usize = 3;

/// Bind `reference` through the six steps in order. `definitions` is every definition the caller
/// has for the name (any file); the function filters it as each step requires.
pub fn resolve(
    language: Language,
    reference: &Reference,
    scope: &Scope,
    definitions: &[Candidate],
) -> Resolution {
    let named: Vec<&Candidate> = definitions
        .iter()
        .filter(|candidate| candidate.name == reference.name)
        .collect();

    // 1. Local scope: a name bound in this file's own scope.
    if reference.qualifier.is_none() {
        if let Some(id) = scope.locals.get(&reference.name) {
            return Resolution::bound(id, Step::LocalScope);
        }
    }

    // 2. An import alias: the first segment of the reference, or the bare name, is imported.
    let head = reference
        .qualifier
        .as_deref()
        .and_then(|qualifier| {
            qualifier
                .split(&[':', '.'][..])
                .find(|part| !part.is_empty())
        })
        .unwrap_or(&reference.name);
    if let Some(ids) = scope.imports.get(head) {
        let hit: Vec<&Candidate> = named
            .iter()
            .copied()
            .filter(|candidate| ids.contains(&candidate.id) || ids.contains(&candidate.path))
            .collect();
        if hit.len() == 1 {
            return Resolution::bound(&hit[0].id, Step::ImportAlias);
        }
        // An alias that brings in exactly one id and names it directly (`use a::b as c`).
        if reference.qualifier.is_none() && ids.len() == 1 {
            if let Some(candidate) = definitions.iter().find(|candidate| candidate.id == ids[0]) {
                return Resolution::bound(&candidate.id, Step::ImportAlias);
            }
        }
    }

    // 3. The receiver's known type: `self`, an annotated binding, a parameter or field type.
    if let Some(qualifier) = reference.qualifier.as_deref() {
        let receiver = qualifier
            .split(&[':', '.'][..])
            .find(|part| !part.is_empty())
            .unwrap_or(qualifier);
        let type_name = if receiver == language.receiver_token() {
            reference.enclosing_container.as_deref()
        } else {
            scope.receiver_types.get(receiver).map(String::as_str)
        };
        if let Some(type_name) = type_name {
            let members: Vec<&Candidate> = named
                .iter()
                .copied()
                .filter(|candidate| candidate.container.as_deref() == Some(type_name))
                .collect();
            if members.len() == 1 {
                return Resolution::bound(&members[0].id, Step::ReceiverType);
            }
        }
    }

    // 4. A qualified path: the qualifier names the container or the module path of the target.
    if let Some(qualifier) = reference.qualifier.as_deref() {
        let last = qualifier
            .rsplit(&[':', '.'][..])
            .find(|part| !part.is_empty())
            .unwrap_or(qualifier);
        let hit: Vec<&Candidate> = named
            .iter()
            .copied()
            .filter(|candidate| {
                candidate.container.as_deref() == Some(last) || module_stem(&candidate.path) == last
            })
            .collect();
        if hit.len() == 1 {
            return Resolution::bound(&hit[0].id, Step::QualifiedPath);
        }
    }

    // 5. The only exported definition with that name.
    let exported: Vec<&Candidate> = named
        .iter()
        .copied()
        .filter(|candidate| candidate.exported)
        .collect();
    if exported.len() == 1 {
        return Resolution::bound(&exported[0].id, Step::OnlyExported);
    }

    // 6. A name match among a few candidates: the same file's definition wins, else the
    // alphabetically first of at most FEW_CANDIDATES, with the rest listed.
    if !named.is_empty() && named.len() <= FEW_CANDIDATES {
        let same_file: Vec<&Candidate> = named
            .iter()
            .copied()
            .filter(|candidate| candidate.path == reference.from_path)
            .collect();
        let ids: BTreeSet<&str> = named
            .iter()
            .map(|candidate| candidate.id.as_str())
            .collect();
        let chosen = if same_file.len() == 1 {
            same_file[0].id.as_str()
        } else {
            ids.iter().next().copied().unwrap_or("")
        };
        if !chosen.is_empty() && (same_file.len() == 1 || ids.len() == 1) {
            return Resolution::bound(chosen, Step::NameAmongFew);
        }
        return Resolution::unbound(ids.into_iter().map(str::to_owned).collect());
    }
    Resolution::unbound(Vec::new())
}

/// The file's stem without directory or extension; `mod.rs`, `lib.rs`, `index.ts` and
/// `__init__.py` take the parent directory's name.
fn module_stem(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(path);
    let stem = file.split('.').next().unwrap_or(file);
    if matches!(stem, "mod" | "lib" | "index" | "__init__") {
        return parts.next().unwrap_or(stem);
    }
    stem
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(
        id: &str,
        path: &str,
        name: &str,
        exported: bool,
        container: Option<&str>,
    ) -> Candidate {
        Candidate {
            id: id.into(),
            path: path.into(),
            name: name.into(),
            exported,
            container: container.map(str::to_owned),
        }
    }

    fn reference(name: &str, qualifier: Option<&str>) -> Reference {
        Reference {
            from_path: "src/a.rs".into(),
            name: name.into(),
            qualifier: qualifier.map(str::to_owned),
            enclosing_container: Some("Widget".into()),
        }
    }

    #[test]
    fn local_scope_wins_over_everything() {
        let mut scope = Scope::default();
        scope.locals.insert("run".into(), "local:run".into());
        let defs = [cand("sym:run", "src/b.rs", "run", true, None)];
        let out = resolve(Language::Rust, &reference("run", None), &scope, &defs);
        assert_eq!(out.step, Some(Step::LocalScope));
        assert_eq!(out.rank, 4);
    }

    #[test]
    fn import_alias_binds_the_imported_definition() {
        let mut scope = Scope::default();
        scope.imports.insert("run".into(), vec!["sym:run-b".into()]);
        let defs = [
            cand("sym:run-b", "src/b.rs", "run", true, None),
            cand("sym:run-c", "src/c.rs", "run", true, None),
        ];
        let out = resolve(Language::TypeScript, &reference("run", None), &scope, &defs);
        assert_eq!(out.target.as_deref(), Some("sym:run-b"));
        assert_eq!(out.step, Some(Step::ImportAlias));
    }

    #[test]
    fn self_receiver_binds_to_the_enclosing_type() {
        let defs = [
            cand("sym:w-go", "src/a.rs", "go", false, Some("Widget")),
            cand("sym:g-go", "src/g.rs", "go", false, Some("Gadget")),
        ];
        let out = resolve(
            Language::Rust,
            &reference("go", Some("self")),
            &Scope::default(),
            &defs,
        );
        assert_eq!(out.target.as_deref(), Some("sym:w-go"));
        assert_eq!(out.step, Some(Step::ReceiverType));
    }

    #[test]
    fn qualified_path_then_unique_export_then_few_then_unbound() {
        let defs = [
            cand("sym:u-build", "src/util.rs", "build", false, None),
            cand("sym:o-build", "src/other.rs", "build", false, None),
        ];
        let out = resolve(
            Language::Rust,
            &reference("build", Some("util")),
            &Scope::default(),
            &defs,
        );
        assert_eq!(out.step, Some(Step::QualifiedPath));

        let single = [cand("sym:x", "src/x.rs", "only", true, None)];
        let out = resolve(
            Language::Python,
            &reference("only", None),
            &Scope::default(),
            &single,
        );
        assert_eq!(out.step, Some(Step::OnlyExported));
        assert_eq!(out.rank, 3);

        let two = [
            cand("sym:p", "src/p.rs", "dup", false, None),
            cand("sym:q", "src/q.rs", "dup", false, None),
        ];
        let out = resolve(
            Language::Rust,
            &reference("dup", None),
            &Scope::default(),
            &two,
        );
        assert_eq!(out.target, None);
        assert_eq!(out.candidates.len(), 2);

        let out = resolve(
            Language::Rust,
            &reference("ghost", None),
            &Scope::default(),
            &two,
        );
        assert_eq!(out.rank, 0);
    }
}
