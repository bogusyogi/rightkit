use std::path::Path;

use rightkit_agent_syntax::{parse, Lang};

#[test]
fn every_selected_language_parses_with_its_grammar() {
    for (file, lang, source) in [
        ("a.rs", Lang::Rust, "fn a() {}"),
        ("a.py", Lang::Python, "def a():\n    pass\n"),
        ("a.go", Lang::Go, "package a\nfunc a() {}\n"),
        ("a.jsx", Lang::JavaScript, "const a = <div />;"),
        ("a.mts", Lang::TypeScript, "const a: number = 1;"),
        ("a.tsx", Lang::Tsx, "const a = <div />;"),
    ] {
        assert_eq!(Lang::of(Path::new(file)), Some(lang), "{file}");
        let tree = parse(lang, source).expect(file);
        assert!(!tree.root_node().has_error(), "{file}");
    }
    assert_eq!(Lang::of(Path::new("a.txt")), None);
}
