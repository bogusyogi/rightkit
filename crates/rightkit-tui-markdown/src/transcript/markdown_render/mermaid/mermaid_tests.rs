use ratatui::text::Text;

/// Test-only view of the rendered lines, without hyperlink metadata.
fn render_markdown_text_with_width(input: &str, width: Option<usize>) -> Text<'static> {
    let cwd = std::env::current_dir().ok();
    Text::from(
        crate::transcript::markdown_render::render_markdown_lines_with_width_and_cwd(
            input,
            width,
            cwd.as_deref(),
        )
        .into_iter()
        .map(|line| line.line)
        .collect::<Vec<_>>(),
    )
}

fn markdown_text(source: &str, width: usize) -> String {
    render_markdown_text_with_width(source, Some(width))
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn mermaid_fences_use_native_renderer_for_every_family() {
    for source in [
        "%% heading\nflowchart TD; A --> B",
        "graph LR; A --> B",
        "flowchart; A -- send --> B & C; B <-.-> C",
        "sequenceDiagram; A->>B: request; B-->>A: response",
        "stateDiagram-v2; [*] --> Active; Active --> [*]",
        "stateDiagram; [*] --> Active; Active --> [*]",
        "classDiagram; Order \"1\" *-- \"many\" Item : contains",
        "erDiagram; CUSTOMER ||--o{ ORDER : places",
    ] {
        let markdown = format!("```mermaid title=example\n{source}\n```\n");
        assert_eq!(
            markdown_text(&markdown, /*width*/ 100),
            super::engine::render_spans(source, 100)
                .unwrap()
                .into_iter()
                .map(|row| row.into_iter().map(|span| span.text).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

#[test]
fn mermaid_entities_keep_source() {
    let source = "```mermaid\nsequenceDiagram\nA->>B: &amp;\n```";
    let output = markdown_text(source, /*width*/ 100);
    assert!(output.ends_with(&markdown_text(
        &source.replacen("mermaid", "unknown", /*count*/ 1),
        /*width*/ 100,
    )));
}

#[test]
fn mermaid_unclosed_blocks_keep_source_without_notice() {
    for (source, width) in [
        ("```mermaid\nflowchart LR\nA --> B\n", 80),
        ("```mermaid\nflowchart TD\nA[unfinished\n", 80),
        ("````mermaid\nflowchart LR\nA --> B\n```\n", 80),
        ("> ```mermaid\n> flowchart LR\n> A --> B\n", 80),
    ] {
        assert_eq!(
            markdown_text(source, width),
            markdown_text(&source.replacen("mermaid", "unknown", /*count*/ 1), width),
            "source: {source:?}",
        );
    }
}

#[test]
fn mermaid_fallback_notices_preserve_source() {
    for (name, source, width) in [
        ("invalid", "```mermaid\nflowchart LR\nA[unfinished\n```", 80),
        ("unsupported", "```mermaid\ngantt\n\"Cats\": 2\n```", 80),
        (
            "unsupported shape after supported edges",
            "```mermaid\nflowchart TD\nP --> Q\nA[(Database)]\n```",
            80,
        ),
        (
            "Markdown string after supported edges",
            "```mermaid\nflowchart TD\nP --> Q\nA[\"`hello **world**`\"]\n```",
            80,
        ),
        (
            "too wide",
            "```mermaid\nflowchart LR\nA[Request] --> B[Reply]\n```",
            8,
        ),
        (
            "limit",
            "```mermaid\nflowchart TD\nA[This label exceeds the forty column limit]\n```",
            80,
        ),
    ] {
        let output = render_markdown_text_with_width(source, Some(width)).to_string();
        assert!(
            output.ends_with(&markdown_text(
                &source.replacen("mermaid", "unknown", /*count*/ 1),
                width,
            )),
            "{name}: {output:?}"
        );
    }
}
