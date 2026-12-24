//! The ways to write the one file a call's path opens, and which of them a rule's value is
//! compared with. The permission rules and the ABAC rules judge every path through this.

use crate::deny_globs::{
    collapse_dots, collapse_dots_as_named, opened_spelling, starts_at_the_top,
};

/// The ways to write a call's path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathNames {
    /// Spellings of the file the disk opens: below the workspace, and from the top of the disk.
    /// Every rule is judged on these, and an Allow on nothing else.
    pub opened: Vec<String>,
    /// Other names for what the call wrote, such as the name of a link. A Deny or an Ask also
    /// looks at these, so they can only make a decision stricter. Empty for a file the call did
    /// not write: an ABAC rule then judges `opened` alone.
    pub named: Vec<String>,
}

impl PathNames {
    /// What the text alone says of `written`, for a caller that does not ask the disk.
    pub fn lexical(written: &str) -> Self {
        Self {
            opened: vec![keep_closing_slash(written, opened_spelling(written))],
            named: std::iter::once(collapse_dots(written))
                .chain(collapse_dots_as_named(written))
                .map(|name| keep_closing_slash(written, name))
                .collect(),
        }
    }
}

/// `name`, a spelling of `written`: a folder keeps its closing slash, and nothing left is `.`.
pub fn keep_closing_slash(written: &str, mut name: String) -> String {
    if name.is_empty() {
        name.push('.');
    }
    let folder = written.ends_with('/') || (cfg!(windows) && written.ends_with('\\'));
    if folder && !name.ends_with('/') {
        name.push('/');
    }
    name
}

/// Whether `test` accepts a spelling in `names` that `value` may be compared with. A relative value
/// names a place below the workspace, so the folders above it are no part of `**/private/**`.
/// `contains` is for a value looked for anywhere in a path.
pub(crate) fn any_spelling(
    names: &[String],
    value: &str,
    contains: bool,
    test: impl Fn(&str) -> bool,
) -> bool {
    let below = || names.iter().filter(|name| !starts_at_the_top(name));
    let from_the_top = || names.iter().filter(|name| starts_at_the_top(name));
    let written_in_full =
        starts_at_the_top(value) && (!contains || names_the_workspace(names, value));
    // Outside the workspace there is only the way from the top.
    if written_in_full || below().next().is_none() {
        from_the_top().any(|name| test(name))
    } else if contains {
        // `/private/` is a folder anywhere in the workspace, also at its top.
        below().any(|name| test(&format!("/{name}")))
    } else {
        below().any(|name| test(name))
    }
}

/// Whether `value` starts with the workspace: what stands before a spelling below it in one from
/// the top.
fn names_the_workspace(names: &[String], value: &str) -> bool {
    names
        .iter()
        .filter(|below| !starts_at_the_top(below))
        .any(|below| {
            names
                .iter()
                .filter(|full| starts_at_the_top(full))
                .filter_map(|full| full.strip_suffix(below.as_str())?.strip_suffix('/'))
                .filter(|workspace| !workspace.is_empty())
                .filter_map(|workspace| value.strip_prefix(workspace))
                .any(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}
