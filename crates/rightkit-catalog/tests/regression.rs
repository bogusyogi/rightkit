//! Behavioral regression tests for `rightkit-catalog`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_catalog::{
    check, generate, load_dir, parse_catalog, placeholders, Catalogs, Finding, Target,
    REFERENCE_LOCALE,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rightkit-catalog-reg-{}-{}-{id}",
            std::process::id(),
            label
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn target_parse_recognizes_all_aliases_and_rejects_unknown() {
    assert_eq!(Target::parse("ts"), Some(Target::TypeScript));
    assert_eq!(Target::parse("typescript"), Some(Target::TypeScript));
    assert_eq!(Target::parse("rs"), Some(Target::Rust));
    assert_eq!(Target::parse("rust"), Some(Target::Rust));
    assert_eq!(Target::parse("swift"), Some(Target::Swift));
    assert_eq!(Target::parse("python"), None);
    assert_eq!(Target::parse(""), None);
}

#[test]
fn parse_catalog_flattens_nested_objects_and_rejects_invalid_shapes() {
    let flat = parse_catalog(
        "en.json",
        r#"{"menu": {"file": {"open": "Open", "save": "Save"}}, "title": "App"}"#,
    )
    .expect("valid nested catalog");

    assert_eq!(flat.get("menu.file.open").map(String::as_str), Some("Open"));
    assert_eq!(flat.get("menu.file.save").map(String::as_str), Some("Save"));
    assert_eq!(flat.get("title").map(String::as_str), Some("App"));
    assert_eq!(flat.len(), 3);

    // Non-object top level rejected.
    assert!(parse_catalog("bad.json", r#""just a string""#).is_err());
    assert!(parse_catalog("bad.json", r#"["a", "b"]"#).is_err());

    // Non-string leaves rejected (numbers, bools, nulls, arrays).
    assert!(parse_catalog("bad.json", r#"{"count": 42}"#).is_err());
    assert!(parse_catalog("bad.json", r#"{"flag": true}"#).is_err());
    assert!(parse_catalog("bad.json", r#"{"empty": null}"#).is_err());
    assert!(parse_catalog("bad.json", r#"{"list": ["a"]}"#).is_err());

    // Keys that are empty or contain '.' are rejected to prevent flattening ambiguity.
    assert!(parse_catalog("bad.json", r#"{"": "oops"}"#).is_err());
    assert!(parse_catalog("bad.json", r#"{"menu.open": "Open"}"#).is_err());

    // Malformed JSON rejected.
    assert!(parse_catalog("bad.json", r#"{"menu": "#).is_err());
}

#[test]
fn placeholders_extracts_sorted_unique_names_and_ignores_escaped_braces() {
    assert_eq!(
        placeholders("Moved {count} files from {src} to {dst} ({count} total)"),
        vec!["count".to_string(), "dst".to_string(), "src".to_string()]
    );
    assert_eq!(
        placeholders("Literal {{not_a_placeholder}} and {real}"),
        vec!["real".to_string()]
    );
    assert_eq!(
        placeholders("ICU { count , plural, one {1 item} other {# items} }"),
        vec!["count".to_string()]
    );
    assert!(placeholders("No placeholders {{escaped}} or {} or {   }").is_empty());
}

#[test]
fn check_detects_missing_empty_extra_and_placeholder_mismatches() {
    assert_eq!(REFERENCE_LOCALE, "en");

    let mut catalogs = Catalogs::new();
    catalogs.insert(
        "en".into(),
        BTreeMap::from([
            ("greeting".into(), "Hello {name}".into()),
            ("ok".into(), "OK".into()),
            ("empty_check".into(), "Present".into()),
        ]),
    );
    catalogs.insert(
        "de".into(),
        BTreeMap::from([
            ("greeting".into(), "Hallo {user}".into()),
            ("empty_check".into(), "   ".into()),
            ("stale".into(), "Veraltet".into()),
        ]),
    );

    let findings = check(&catalogs);
    assert!(findings.contains(&Finding::Missing {
        locale: "de".into(),
        key: "ok".into(),
    }));
    assert!(findings.contains(&Finding::Missing {
        locale: "de".into(),
        key: "empty_check".into(),
    }));
    assert!(findings.contains(&Finding::Extra {
        locale: "de".into(),
        key: "stale".into(),
    }));
    assert!(findings.contains(&Finding::Placeholders {
        locale: "de".into(),
        key: "greeting".into(),
        english: vec!["name".into()],
        found: vec!["user".into()],
    }));
    assert_eq!(findings.len(), 4);

    // Display formatting stays informative and stable.
    assert_eq!(
        Finding::Missing {
            locale: "de".into(),
            key: "ok".into(),
        }
        .to_string(),
        "de: missing ok"
    );
    assert_eq!(
        Finding::Extra {
            locale: "de".into(),
            key: "stale".into(),
        }
        .to_string(),
        "de: stale is not in en"
    );

    // Fix the German catalog and confirm completeness passes with zero findings.
    catalogs.insert(
        "de".into(),
        BTreeMap::from([
            ("greeting".into(), "Hallo {name}".into()),
            ("ok".into(), "OK".into()),
            ("empty_check".into(), "Vorhanden".into()),
        ]),
    );
    assert!(check(&catalogs).is_empty());
}

#[test]
fn load_dir_requires_en_json_and_ignores_non_json_files() {
    let dir = TempDir::new("load");
    std::fs::write(dir.path.join("de.json"), r#"{"ok": "OK"}"#).expect("write de");
    std::fs::write(dir.path.join("README.txt"), "ignore me").expect("write txt");

    // Without en.json, load_dir must fail.
    let err = load_dir(&dir.path).expect_err("en.json is required");
    assert!(err.contains("en.json is required"), "unexpected err: {err}");

    std::fs::write(dir.path.join("en.json"), r#"{"ok": "OK"}"#).expect("write en");
    let loaded = load_dir(&dir.path).expect("load succeeds with en.json");
    assert_eq!(loaded.keys().cloned().collect::<Vec<_>>(), vec!["de", "en"]);
    assert!(check(&loaded).is_empty());
}

#[test]
fn generate_emits_deterministic_and_properly_escaped_ts_rust_and_swift() {
    let mut catalogs = Catalogs::new();
    catalogs.insert(
        "en".into(),
        BTreeMap::from([
            ("menu.open".into(), "Open \"File\"\nPath\\1\t\x07".into()),
            ("ok".into(), "OK".into()),
        ]),
    );
    catalogs.insert("zh-hant".into(), BTreeMap::new());

    // TypeScript output
    let ts1 = generate(&catalogs, Target::TypeScript);
    let ts2 = generate(&catalogs, Target::TypeScript);
    assert_eq!(ts1, ts2, "TypeScript generation must be deterministic");
    assert!(ts1.contains("export const messages = {"));
    assert!(ts1.contains("export type Locale = keyof typeof messages;"));
    assert!(ts1.contains("export type MessageKey = keyof (typeof messages)[\"en\"];"));
    assert!(ts1.contains("\"menu.open\": \"Open \\\"File\\\"\\nPath\\\\1\\t\\u0007\","));

    // Rust output normalizes locale identifiers (zh-hant -> MESSAGES_ZH_HANT)
    let rs = generate(&catalogs, Target::Rust);
    assert!(rs.contains("pub static MESSAGES_EN: Table = &["));
    assert!(rs.contains("pub static MESSAGES_ZH_HANT: Table = &["));
    assert!(rs.contains("pub static LOCALES: &[&str] = &[\"en\", \"zh-hant\"];"));
    assert!(rs.contains("\"zh-hant\" => Some(MESSAGES_ZH_HANT),"));

    // Swift output emits `[:]` for empty tables and Swift `\u{7}` escapes for control chars
    let swift = generate(&catalogs, Target::Swift);
    assert!(swift.contains("public enum Catalog {"));
    assert!(swift
        .contains("private static let messages_ZH_HANT: [String: String] = [\n        :\n    ]"));
    assert!(swift.contains("\"Open \\\"File\\\"\\nPath\\\\1\\t\\u{7}\""));
    assert!(swift.contains("\"zh-hant\": messages_ZH_HANT,"));
}
