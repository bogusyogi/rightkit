//! Which hint card a kind name stands for: one the host draws itself, or a text card from its
//! catalog.

use crate::hint::HintContent;
use crate::tip::{catalog_entry, CatalogSchema};

/// The number a native view reads for a hint kind: its place in `kinds` counted from 1, and 0 for
/// no hint or a kind that is not listed.
pub fn view_code(kinds: &[&str], kind: Option<&str>) -> i32 {
    kind.and_then(|kind| kinds.iter().position(|name| *name == kind))
        .map_or(0, |index| index as i32 + 1)
}

/// `builtins` are the host's own kinds with their auto-hide delays and take precedence; any other
/// kind is looked up in `catalog_json` and hides after `catalog_hide_ms`.
pub fn hint_content(
    builtins: &[(&str, Option<u64>)],
    schema: &CatalogSchema<'_>,
    catalog_json: &str,
    catalog_hide_ms: u64,
    kind: &str,
) -> Option<HintContent> {
    if let Some((_, hide_after_ms)) = builtins.iter().find(|(name, _)| *name == kind) {
        return Some(HintContent::new(kind, *hide_after_ms));
    }
    catalog_entry(schema, catalog_json, kind)
        .map(|(title, body)| HintContent::new(kind, Some(catalog_hide_ms)).with_text(&title, &body))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: CatalogSchema<'static> = CatalogSchema {
        platform: "windows",
        any_platform: "both",
        skip_prefix: '_',
    };
    const CATALOG: &str = r#"{"tip":{"title":"T","body":"B"}}"#;

    #[test]
    fn a_builtin_wins_and_the_rest_come_from_the_catalog() {
        let content = |kind| hint_content(&[("own", None)], &SCHEMA, CATALOG, 8000, kind);
        assert_eq!(content("own"), Some(HintContent::new("own", None)));
        assert_eq!(
            content("tip"),
            Some(HintContent::new("tip", Some(8000)).with_text("T", "B"))
        );
        assert_eq!(content("absent"), None);
    }
}
