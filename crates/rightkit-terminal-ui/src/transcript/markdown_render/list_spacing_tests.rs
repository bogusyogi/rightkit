//! Width-aware list policies preserve nested layout, paragraphs, and semantic link metadata.

use super::ListSpacing;
use crate::transcript::markdown::render_markdown_agent_with_list_spacing;

#[test]
fn list_spacing_preserves_links_and_source_when_removing_separators() {
    let source = "- [One](https://example.com/one)\n- [Two](https://example.com/two)\n- Three";
    let render = |spacing| {
        render_markdown_agent_with_list_spacing(
            source,
            Some(100),
            /*cwd*/ None,
            /*inline_visualization_context*/ None,
            spacing,
        )
    };
    let compact = render(ListSpacing::AfterMultiline);
    let uniform = render(ListSpacing::Uniform);
    assert_eq!(&compact, &uniform);
    assert_eq!(
        compact.iter().map(|line| &line.source).collect::<Vec<_>>(),
        uniform.iter().map(|line| &line.source).collect::<Vec<_>>()
    );
}
