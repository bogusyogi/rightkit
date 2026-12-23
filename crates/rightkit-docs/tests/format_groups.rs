//! The format table's groups and stream extensions. The table is compiled in, so these tests read
//! the same rows the reader and the association registration use.

#![cfg(feature = "files")]

use rightkit_docs::files::{format_groups, openable_extensions, stream_extensions};

fn group<'a>(groups: &'a [(&'static str, Vec<&'static str>)], id: &str) -> &'a [&'static str] {
    groups
        .iter()
        .find(|(format, _)| *format == id)
        .map(|(_, extensions)| extensions.as_slice())
        .unwrap_or_else(|| panic!("no group for format {id}"))
}

#[test]
fn groups_follow_table_order_with_one_entry_per_format() {
    let groups = format_groups();
    let ids: Vec<&str> = groups.iter().map(|(format, _)| *format).collect();
    assert_eq!(ids, ["md", "mdx", "txt", "pdf", "html", "docx", "image"]);
}

#[test]
fn every_table_extension_appears_once_in_its_format_group() {
    let groups = format_groups();
    let flattened: Vec<&str> = groups
        .iter()
        .flat_map(|(_, extensions)| extensions.iter().copied())
        .collect();
    assert_eq!(flattened.len(), openable_extensions().len());
    let mut sorted = flattened.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        flattened.len(),
        "an extension is listed twice"
    );
}

#[test]
fn markdown_and_mdx_groups_hold_their_extensions() {
    let groups = format_groups();
    assert_eq!(group(&groups, "md"), ["md", "markdown"]);
    assert_eq!(group(&groups, "mdx"), ["mdx"]);
    assert_eq!(group(&groups, "pdf"), ["pdf"]);
    assert_eq!(group(&groups, "html"), ["html", "htm"]);
    assert_eq!(group(&groups, "docx"), ["docx"]);
}

#[test]
fn text_group_holds_plain_text_and_code_extensions() {
    let groups = format_groups();
    let text = group(&groups, "txt");
    assert_eq!(text.first(), Some(&"txt"));
    for extension in ["rs", "json", "makefile", "dockerfile"] {
        assert!(text.contains(&extension), "text group lacks {extension}");
    }
    assert!(!text.contains(&"md"));
}

#[test]
fn image_group_holds_every_image_extension() {
    let groups = format_groups();
    assert_eq!(
        group(&groups, "image"),
        [
            "png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "ico", "avif", "tif", "tiff",
            "heic", "heif",
        ]
    );
}

#[test]
fn stream_serves_pdf_docx_and_images_only() {
    let stream = stream_extensions();
    assert_eq!(stream.len(), 2 + group(&format_groups(), "image").len());
    assert!(stream.contains(&"pdf"));
    assert!(stream.contains(&"docx"));
    assert!(stream.contains(&"heif"));
    for extension in ["md", "txt", "html", "mdx", "rs"] {
        assert!(!stream.contains(&extension), "stream serves {extension}");
    }
}

#[test]
fn stream_extensions_keep_table_order() {
    let stream = stream_extensions();
    let openable = openable_extensions();
    let positions: Vec<usize> = stream
        .iter()
        .map(|ext| {
            openable
                .iter()
                .position(|item| item == ext)
                .expect("in table")
        })
        .collect();
    let mut sorted = positions.clone();
    sorted.sort_unstable();
    assert_eq!(positions, sorted);
}
