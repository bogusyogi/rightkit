use super::WebLinkDisplay;
use crate::terminal::capability::Multiplexer;
use crate::terminal::capability::TerminalInfo;
use crate::terminal::capability::TerminalName;
use crate::terminal::hyperlinks::HyperlinkLine;
use crate::terminal::hyperlinks::TerminalHyperlink;
use crate::transcript::markdown_render::render_markdown_lines_with_width_cwd_and_hidden_link_destinations;
use crate::transcript::markdown_render::render_streaming_markdown_lines_with_width_and_cwd;
use crate::transcript::style::accent_color;
use ratatui::style::Style;
use ratatui::style::Stylize;
use std::collections::BTreeSet;

#[test]
fn bare_urls_keep_their_targets_and_surrounding_prose() {
    let lines = render(
        "界 (https://example.com/a); https://example.com/b! **https://example.com/c**",
        /*width*/ 100,
        WebLinkDisplay::LabelOnly,
    );
    assert_eq!(
        lines
            .iter()
            .map(|line| line.line.to_string())
            .collect::<Vec<_>>(),
        vec!["界 (https://example.com/a); https://example.com/b! https://example.com/c"],
    );
    assert_eq!(
        lines[0]
            .hyperlinks
            .iter()
            .map(|link| link.destination.as_str())
            .collect::<Vec<_>>(),
        vec![
            "https://example.com/a",
            "https://example.com/b",
            "https://example.com/c",
        ],
    );
}

#[test]
fn bare_url_styling_preserves_tabs_and_unicode() {
    let line = super::style_bare_web_urls(
        "界\t(https://example.com).",
        Style::new().fg(accent_color()).underlined(),
    );
    assert_eq!(line.line.to_string(), "界\t(https://example.com).");
    assert_eq!(
        line.hyperlinks
            .iter()
            .map(|link| link.destination.as_str())
            .collect::<Vec<_>>(),
        vec!["https://example.com"],
    );
}

fn terminal(name: TerminalName) -> TerminalInfo {
    TerminalInfo {
        name,
        term_program: None,
        version: None,
        term: None,
        multiplexer: None,
    }
}

fn render(markdown: &str, width: usize, display: WebLinkDisplay) -> Vec<HyperlinkLine> {
    render_markdown_lines_with_width_cwd_and_hidden_link_destinations(
        markdown,
        Some(width),
        /*cwd*/ None,
        &|destination| display.hide_destination(destination),
    )
}

#[test]
fn supporting_terminals_render_only_the_label_and_keep_its_target() {
    for name in [
        TerminalName::Ghostty,
        TerminalName::Iterm2,
        TerminalName::WezTerm,
        TerminalName::Kitty,
        TerminalName::VsCode,
        TerminalName::Alacritty,
        TerminalName::WindowsTerminal,
        TerminalName::Konsole,
        TerminalName::GnomeTerminal,
        TerminalName::Vte,
    ] {
        let display = WebLinkDisplay::for_terminal(&terminal(name), /*term*/ None);
        for (markdown, label) in [
            ("[label](https://example.com)", "label"),
            ("[`label`](https://example.com)", "label"),
            ("[**label**](https://example.com)", "label"),
            ("[*label*](https://example.com)", "label"),
            ("[<b>](https://example.com)", "<b>"),
            (
                "[https://example.com](https://example.com)",
                "https://example.com",
            ),
        ] {
            assert_eq!(
                render(markdown, /*width*/ 80, display)
                    .into_iter()
                    .map(|line| (line.line.to_string(), line.hyperlinks))
                    .collect::<Vec<_>>(),
                vec![(
                    label.to_string(),
                    vec![TerminalHyperlink::web(
                        0..label.len(),
                        "https://example.com".into(),
                    )],
                )],
                "terminal: {name:?}"
            );
        }
    }
}

#[test]
fn unknown_terminals_and_multiplexers_keep_visible_destinations() {
    let mut tmux = terminal(TerminalName::Ghostty);
    tmux.multiplexer = Some(Multiplexer::Tmux);
    let mut zellij = terminal(TerminalName::Ghostty);
    zellij.multiplexer = Some(Multiplexer::Zellij);
    let markdown = "[label](https://example.com)";
    let expected = render(markdown, /*width*/ 80, WebLinkDisplay::WithDestination);
    for (terminal, term) in [
        (terminal(TerminalName::Unknown), None),
        (terminal(TerminalName::AppleTerminal), None),
        (terminal(TerminalName::Dumb), None),
        (tmux, None),
        (zellij, None),
        (terminal(TerminalName::Ghostty), Some("screen-256color")),
        (terminal(TerminalName::Ghostty), Some("tmux-256color")),
        (terminal(TerminalName::Ghostty), Some("dumb")),
    ] {
        assert_eq!(
            render(
                markdown,
                /*width*/ 80,
                WebLinkDisplay::for_terminal(&terminal, term),
            ),
            expected,
        );
    }
}

#[test]
fn label_only_policy_keeps_non_web_links_and_literal_urls_unchanged() {
    let markdown = "[file](./src/main.rs) [mail](mailto:a@example.com)\n\nhttps://example.com\n\n`https://example.com/code`";
    assert_eq!(
        render(markdown, /*width*/ 80, WebLinkDisplay::LabelOnly),
        render(markdown, /*width*/ 80, WebLinkDisplay::WithDestination),
    );
}

#[test]
fn empty_web_link_labels_keep_a_visible_destination() {
    for markdown in [
        "[](https://example.com)",
        "[ ](https://example.com)",
        "[\u{200d}](https://example.com)",
    ] {
        assert_eq!(
            render(markdown, /*width*/ 80, WebLinkDisplay::LabelOnly),
            render(markdown, /*width*/ 80, WebLinkDisplay::WithDestination),
        );
    }
}

#[test]
fn label_only_web_links_keep_targets_after_prose_and_table_wrapping() {
    let links = "[plain label](https://example.com/plain) [`code label`](https://example.com/code) [<b>](https://example.com/html)";
    for markdown in [
        links.to_string(),
        format!("| Links |\n| --- |\n| {links} |"),
    ] {
        for width in [12, 40] {
            let lines = render(&markdown, width, WebLinkDisplay::LabelOnly);
            let targets = lines
                .iter()
                .flat_map(|line| &line.hyperlinks)
                .map(|link| link.destination.as_str())
                .collect::<BTreeSet<_>>();
            assert_eq!(
                targets,
                BTreeSet::from([
                    "https://example.com/plain",
                    "https://example.com/code",
                    "https://example.com/html",
                ]),
            );
            assert!(
                lines
                    .iter()
                    .all(|line| !line.line.to_string().contains("https://"))
            );
        }
    }
}

#[test]
fn streaming_and_full_render_agree_with_label_only_links() {
    let markdown = "See [**label**](https://example.com).\n\n| Resource |\n| --- |\n| [`code`](https://example.com/code) |\n\nTrailing text.";
    let display = WebLinkDisplay::LabelOnly;
    for width in [12, 40] {
        for end in 1..=markdown.len() {
            let prefix = &markdown[..end];
            let streamed = render_streaming_markdown_lines_with_width_and_cwd(
                prefix,
                Some(width),
                /*cwd*/ None,
                &|destination| display.hide_destination(destination),
                crate::transcript::markdown_render::ListSpacing::AfterMultiline,
            );
            assert_eq!(streamed.lines, render(prefix, width, display));
        }
    }
}
