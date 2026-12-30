use super::render::render;
use itertools::Itertools;

/// Plain text of the rendered lines, without styling or hyperlink metadata.
fn plain(source: &str, width: usize) -> String {
    let cwd = std::env::current_dir().ok();
    crate::transcript::markdown_render::render_markdown_lines_with_width_and_cwd(
        source,
        Some(width),
        cwd.as_deref(),
    )
    .into_iter()
    .map(|line| line.line.to_string())
    .join("\n")
}

#[test]
fn unicode_math_accents_reject_ambiguous_arguments() {
    for source in [
        r"\hat{xy}",
        r"\bar{x+y}",
        r"\tilde{x^2}",
        r"\vec{\frac{x}{y}}",
        r"\dot{}",
        r"\ddot{ }",
        r"\hat",
        "\\hat{\u{0302}}",
    ] {
        for display in [false, true] {
            assert_eq!(render(source, display), None, "{source}");
        }
        assert_eq!(
            plain(&format!("\\({source}\\)"), /*width*/ 80),
            format!("\\({source}\\)")
        );
    }
}

#[test]
fn unicode_math_preserves_markdown_contexts() {
    for (source, expected) in [
        (
            r"**$\alpha_1$** &amp; \$5.00 and $\beta^2$",
            "α₁ & $5.00 and β²",
        ),
        (
            r"`$\alpha$` $HOME ${HOME} $(echo x) $5 and $10",
            r"$\alpha$ $HOME ${HOME} $(echo x) $5 and $10",
        ),
        (
            r"[x](https://example.com/$HOME) and $\alpha$",
            "x (https://example.com/$HOME) and α",
        ),
        (r"$\left. x \right|$ $\text{x_y^z}$", " x | x_y^z"),
        (r"\(\alpha^2\)", "α²"),
        (r"Value: <$x$> and <\(\alpha\)>.", "Value: <x> and <α>."),
        (r"$USD$+$\alpha$", "$USD$+α"),
        (r"Costs $5; $\alpha$ and $x^2$.", "Costs $5; α and x²."),
        (r"$HOME then $\alpha$", "$HOME then α"),
        (
            r"Run echo $$ to print PID. Then $\alpha$",
            "Run echo $$ to print PID. Then α",
        ),
    ] {
        assert_eq!(plain(source, /*width*/ 80), expected);
    }
}

#[test]
fn unicode_math_bounds_and_unsupported_input() {
    for source in [
        r"\unknown{x}",
        r"\frac{a}",
        "{x",
        "x}",
        "^2",
        "x^2^3",
        "{a+b}^2",
        "{x^2}^3",
        r"\frac{a}{b}^2",
        r"\sqrt[3]{x}",
        r"\sqrt [3]{x}",
        r"\left x",
        r"\left\alpha x\right\rangle",
        r"\left\ ",
        r"\text{\alpha}",
        r"\begin{matrix}a&b\end{matrix}",
    ] {
        assert_eq!(render(source, /*display*/ false), None, "{source}");
        assert_eq!(
            plain(&format!("\\({source}\\)"), /*width*/ 80),
            format!("\\({source}\\)")
        );
    }
    for source in [
        format!("{}x{}", "{".repeat(/*n*/ 40), "}".repeat(/*n*/ 40)),
        "x".repeat(/*n*/ 300),
        format!("{}x", "\\sqrt".repeat(/*n*/ 100)),
    ] {
        assert_eq!(render(&source, /*display*/ false), None);
    }
}

#[test]
fn unicode_math_oversized_display_does_not_hide_following_inline_math() {
    for (open, close) in [("$$", "$$"), (r"\[", r"\]")] {
        let source = format!(
            "{open}\n{}\n{close}\n\nAfter $\\alpha$.\n",
            "x".repeat(/*n*/ 5000)
        );
        assert!(plain(&source, /*width*/ 80).ends_with("After α."));
    }
}
