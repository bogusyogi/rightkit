//! Which hint card a kind name stands for: one the host draws itself, or a text card from its
//! catalog. [`SwiftHintCatalog`] writes the same catalog's text as Swift source for a native pill.

use std::path::Path;

use serde_json::Value;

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

/// The Swift file a native pill reads its hint text from, for a host's build script. Every name
/// and comment in it is the host's.
///
/// Moved from HeardRight `scripts/gen-hint-catalog-swift.mjs`.
#[derive(Clone, Copy, Debug)]
pub struct SwiftHintCatalog<'a> {
    /// Comment lines above `import Foundation`, each ending in a newline.
    pub header: &'a str,
    /// Doc comment lines of `text(for:)`, each indented four spaces and ending in a newline.
    pub doc: &'a str,
    /// The Swift enum the function is in.
    pub type_name: &'a str,
    /// The Swift enum of the hint cases.
    pub mode_type: &'a str,
    /// `(catalog key, case of mode_type)`; the cases are written in this order.
    pub modes: &'a [(&'a str, &'a str)],
}

impl SwiftHintCatalog<'_> {
    /// The file's text. A key the catalog lacks, or scopes to another platform, gets no case. An
    /// unreadable catalog, or a shown entry without a title and body, is an error.
    pub fn source(&self, schema: &CatalogSchema<'_>, catalog_json: &str) -> Result<String, String> {
        let root: Value = serde_json::from_str(catalog_json)
            .map_err(|error| format!("hint catalog is not JSON: {error}"))?;
        let mut cases = Vec::new();
        for (key, mode) in self.modes {
            let shown = root.get(key).is_some_and(|entry| {
                entry
                    .get("platform")
                    .and_then(Value::as_str)
                    .is_none_or(|platform| {
                        platform == schema.any_platform || platform == schema.platform
                    })
            });
            if !shown {
                continue;
            }
            let (title, body) = catalog_entry(schema, catalog_json, key)
                .ok_or_else(|| format!("hint catalog entry {key} has no title and body"))?;
            cases.push(format!(
                "        case .{mode}: ({}, {})",
                swift_literal(&title),
                swift_literal(&body)
            ));
        }
        let Self {
            header,
            doc,
            type_name,
            mode_type,
            ..
        } = self;
        let cases = cases.join("\n");
        Ok(format!(
            "{header}import Foundation\n\
             \n\
             enum {type_name} {{\n\
             {doc}\
             \x20   static func text(for mode: {mode_type}) -> (title: String, body: String)? {{\n\
             \x20       switch mode {{\n\
             {cases}\n\
             \x20       default: nil\n\
             \x20       }}\n\
             \x20   }}\n\
             }}\n"
        ))
    }

    /// Build script step: writes [`SwiftHintCatalog::source`] of the file `catalog` to `out`, only
    /// when the text differs, and prints the line that reruns the script when `catalog` changes.
    pub fn write(
        &self,
        schema: &CatalogSchema<'_>,
        catalog: &Path,
        out: &Path,
    ) -> Result<(), String> {
        println!("cargo:rerun-if-changed={}", catalog.display());
        let json = std::fs::read_to_string(catalog)
            .map_err(|error| format!("read {}: {error}", catalog.display()))?;
        let text = self.source(schema, &json)?;
        if std::fs::read_to_string(out).is_ok_and(|current| current == text) {
            return Ok(());
        }
        std::fs::write(out, text).map_err(|error| format!("write {}: {error}", out.display()))
    }
}

fn swift_literal(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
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

    #[test]
    fn swift_source_keeps_mode_order_escapes_text_and_skips_other_platforms() {
        let file = SwiftHintCatalog {
            header: "// h\n",
            doc: "    /// d\n",
            type_name: "Catalog",
            mode_type: "Mode",
            modes: &[
                ("b", "second"),
                ("a", "first"),
                ("mac", "mac"),
                ("no", "no"),
            ],
        };
        let json = r#"{"a":{"title":"say \"a\"","body":{"windows":"x\\y"}},
            "b":{"title":"B","body":"B"},"mac":{"platform":"macos","title":"M","body":"M"}}"#;
        let expected = [
            "// h",
            "import Foundation",
            "",
            "enum Catalog {",
            "    /// d",
            "    static func text(for mode: Mode) -> (title: String, body: String)? {",
            "        switch mode {",
            r#"        case .second: ("B", "B")"#,
            r#"        case .first: ("say \"a\"", "x\\y")"#,
            "        default: nil",
            "        }",
            "    }",
            "}",
            "",
        ];
        assert_eq!(file.source(&SCHEMA, json), Ok(expected.join("\n")));
        assert!(file.source(&SCHEMA, r#"{"a":{"title":"T"}}"#).is_err());
        assert!(file.source(&SCHEMA, "{").is_err());
    }
}
