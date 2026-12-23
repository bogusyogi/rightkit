use super::MathMarkdown;
use super::render::render;
use crate::transcript::markdown_render::render_markdown_lines_with_width_and_cwd;
use pulldown_cmark::Options;

/// Plain text of the rendered lines, without styling or hyperlink metadata.
fn plain(source: &str, width: usize) -> String {
    render_markdown_lines_with_width_and_cwd(source, Some(width), None)
        .into_iter()
        .map(|line| line.line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn unicode_math_structured_bounds_and_invalid_input() {
    let source = format!(
        r"\begin{{aligned}}\frac{{a}}{{b}}{}&=0\end{{aligned}}",
        "x".repeat(/*n*/ 252)
    );
    let rendered = render(&source, /*display*/ true).expect("fits the layout width limit");
    assert_eq!(
        render(&source.replace('&', " \n &"), /*display*/ true),
        Some(rendered)
    );
    assert_eq!(
        render(
            &format!(
                r"\begin{{aligned}}{}\end{{aligned}}",
                "x&=1\\\\".repeat(/*n*/ 16)
            ),
            /*display*/ true
        ),
        Some(vec!["x =1"; 16].join("\n"))
    );
    for source in [
        r"\begin{aligned}x&=1",
        r"\begin{aligned}x&=1\end{matrix}",
        r"\begin{aligned}[b]x&=1\end{aligned}",
        r"\begin{aligned}x&={a&b}\end{aligned}",
        r"\begin{aligned}x&=1\\[bad]y&=2\end{aligned}",
        r"\begin{aligned}x&=1\\[NaNmm]y&=2\end{aligned}",
        r"\underset{x}",
        r"\substack{x&y}",
    ] {
        assert_eq!(render(source, /*display*/ true), None, "{source}");
    }
    for source in [
        format!(
            r"\begin{{aligned}}{}\end{{aligned}}",
            "x&=1\\\\".repeat(/*n*/ 17)
        ),
        format!(
            r"\begin{{aligned}}{}x\end{{aligned}}",
            "x&".repeat(/*n*/ 17)
        ),
        format!(r"\boxed{{{}}}", "x".repeat(/*n*/ 254)),
        format!("{}x{}", r"\boxed{".repeat(/*n*/ 40), "}".repeat(/*n*/ 40)),
        format!(r"\substack{{{}}}", "x\\\\".repeat(/*n*/ 17)),
    ] {
        assert_eq!(render(&source, /*display*/ true), None, "{source}");
    }
}

#[test]
fn unicode_math_pending_display_tracks_original_offset() {
    assert_eq!(
        MathMarkdown::new("Prose\n\n$$\nx^2\n\n", Options::empty(), Some(80)).pending_start,
        Some(7)
    );
    assert_eq!(
        MathMarkdown::new("```\n$$\n", Options::empty(), Some(80)).pending_start,
        None
    );
    assert_eq!(
        MathMarkdown::new("echo $$\n", Options::empty(), Some(80)).pending_start,
        None
    );
}

#[test]
fn unicode_math_nested_fractions_and_oversized_pending_stay_source() {
    for source in [r"\frac{\frac{a}{b}}{c}", r"\frac{a}{\frac{b}{c}}"] {
        assert_eq!(render(source, /*display*/ true), None);
    }
    let source = format!("$$\n{}", "x".repeat(/*n*/ 5000));
    assert_eq!(
        MathMarkdown::new(&source, Options::empty(), Some(80)).pending_start,
        None
    );
}

#[test]
fn unicode_math_oversized_display_stays_literal() {
    for (open, close) in [("$$", "$$"), ("\\[", "\\]")] {
        for ending in ["", close] {
            let source = format!("{open}\n{}{ending}", "# x\n- y\n".repeat(/*n*/ 600));
            assert_eq!(plain(&source, /*width*/ 80), source.trim_end());
        }
    }
}

#[test]
fn unicode_math_pending_source_and_pid_boundaries() {
    for (open, close) in [("$$", "$$"), ("\\[", "\\]")] {
        assert_eq!(
            plain(&format!("{open}\nx^2\n\n+y^2\n{close}"), /*width*/ 80),
            "x² +y²"
        );
        let source = format!("{open}\nx\n{close} trailing\n{close}\n\nAfter $\\alpha$.");
        assert_eq!(
            plain(&source, /*width*/ 80),
            format!("{open}\nx\n{close} trailing\n{close}\n\nAfter α.")
        );
    }
    for source in ["$$\n# x\n", "$$\n- x\n", "\\[\n# x\n", "\\[\n- x\n"] {
        assert_eq!(plain(source, /*width*/ 80), source.trim_end());
    }
    let source = format!("{}After $\\alpha$.", "prose \\[\n".repeat(/*n*/ 1000));
    let math = MathMarkdown::new(&source, Options::empty(), Some(80));
    assert_eq!(math.display_ranges.len(), 1);
    assert!(math.replacements.is_empty());
    assert_eq!(
        plain(
            "echo $$\n\n$$\nx^2\n$$\n\nAfter $\\alpha$.",
            /*width*/ 80
        ),
        "echo $$\n\nx²\n\nAfter α."
    );
    assert_eq!(
        plain(
            "$$\nprice=\\$$$\n\nAfter $\\alpha$.\n\n$$\\beta$$",
            /*width*/ 80
        ),
        "$$\nprice=\\$$$\n\nAfter α.\n\nβ"
    );
}
