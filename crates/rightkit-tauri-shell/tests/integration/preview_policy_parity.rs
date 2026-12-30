//! The editor packages repeat the document-preview policies as `<meta>` text for a page shown
//! outside the preview protocol. The two copies must stay identical.
#![cfg(feature = "viewer")]

use rightkit_tauri_shell::preview::{interactive_csp, MDX_CSP};

fn package_source(path: &str) -> String {
    let full = format!("{}/../../packages/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&full).unwrap_or_else(|error| panic!("{full}: {error}"))
}

#[test]
fn the_editor_packages_carry_the_same_preview_policies() {
    let mdx = package_source("markdown-editor/src/documents/mdx/MdxPreviewFrame.tsx");
    assert!(
        mdx.contains(&format!("\"{MDX_CSP}\"")),
        "MDX policy differs"
    );

    // The TypeScript template names the site scheme `${site}`.
    let interactive = interactive_csp("site-marker")
        .unwrap()
        .replace("site-marker", "${site}");
    let html = package_source("html-editor/src/documents/html/htmlInteractive.ts");
    assert!(
        html.contains(&format!("`{interactive}`")),
        "interactive HTML policy differs"
    );
}
