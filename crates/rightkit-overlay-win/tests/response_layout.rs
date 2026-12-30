use std::time::{Duration, Instant};

use rightkit_overlay_win::response_layout::*;

fn plain(runs: &[InlineRun]) -> String {
    runs.iter().map(|run| run.text.as_str()).collect()
}

fn blocks(text: &str) -> Vec<String> {
    parse(text, &Limits::DEFAULT)
        .iter()
        .map(|block| match block {
            TextElement::Heading(level, runs) => format!("h{level} {}", plain(runs)),
            TextElement::Paragraph(runs) => format!("p {}", plain(runs)),
            TextElement::List {
                start,
                items,
                ordered,
            } => {
                let items: Vec<String> = items
                    .iter()
                    .map(|i| format!("{}:{}", i.depth, plain(&i.runs)))
                    .collect();
                format!(
                    "{} {}",
                    if *ordered {
                        format!("ol{start}")
                    } else {
                        "ul".into()
                    },
                    items.join(",")
                )
            }
            TextElement::Quote(runs) => format!("q {}", plain(runs)),
            TextElement::Code { language, text } => format!("code[{language}] {text}"),
            TextElement::Table { headers, rows } => {
                let row = |cells: &Vec<Vec<InlineRun>>| {
                    cells.iter().map(|c| plain(c)).collect::<Vec<_>>().join("/")
                };
                format!(
                    "t {} {}",
                    row(headers),
                    rows.iter().map(row).collect::<Vec<_>>().join(";")
                )
            }
            TextElement::LineBreak => "br".into(),
        })
        .collect()
}

fn rows(text: &str, width: f32) -> Vec<(String, Role, f32)> {
    let doc = ResponseDocument::from_text(text, &Limits::DEFAULT);
    layout(&doc, width, 2.0, &mut |t, _| t.chars().count() as f32)
        .into_iter()
        .map(|l| (l.text, l.role, l.indent))
        .collect()
}

fn texts(text: &str, width: f32) -> Vec<String> {
    rows(text, width).into_iter().map(|(t, _, _)| t).collect()
}

#[test]
fn each_kind_of_block_is_read() {
    let cases: &[(&str, &[&str])] = &[
        ("one\ntwo\r\n\r\nthree", &["p one\ntwo", "p three"]),
        (
            "# Big #\ntext\n### Small",
            &["h1 Big", "p text", "h3 Small"],
        ),
        ("#hashtag", &["p #hashtag"]),
        (
            "- a\n- b\n  - c\n    more\n\n- d",
            &["ul 0:a,0:b,1:c\nmore,0:d"],
        ),
        ("3. a\n4. b\n- c", &["ol3 0:a,0:b", "ul 0:c"]),
        ("2026. was", &["ol2026 0:was"]),
        ("3.14 is pi", &["p 3.14 is pi"]),
        ("> a\n> b\nc", &["q a\nb", "p c"]),
        (
            "```rust ignore\n  fn a() {}\n\n# not a heading\n```\nafter",
            &["code[rust]   fn a() {}\n\n# not a heading", "p after"],
        ),
        ("~~~\n```\n~~~", &["code[] ```"]),
        ("```\nnever closed", &["code[] never closed"]),
        (
            "| a | b |\n|---|:-:|\n| 1 | x \\| y |\n| 2 |",
            &["t a/b 1/x | y;2/"],
        ),
        ("a | b\nplain", &["p a | b\nplain"]),
        ("a\n\n\n\nb", &["p a", "br", "br", "p b"]),
        ("<b>bold</b>", &["p <b>bold</b>"]),
        ("", &[]),
    ];
    for (input, expected) in cases {
        assert_eq!(blocks(input), *expected, "{input:?}");
    }
}

#[test]
fn inline_marks_style_text_and_unclosed_ones_stay_as_typed() {
    let styled = |text: &str| {
        inline(text)
            .into_iter()
            .map(|r| {
                let mut marks = String::new();
                for (on, mark) in [(r.emphasis, 'e'), (r.strong, 's'), (r.code, 'c')] {
                    if on {
                        marks.push(mark);
                    }
                }
                (r.text, marks, r.link.unwrap_or_default())
            })
            .collect::<Vec<_>>()
    };
    let run = |t: &str, m: &str, l: &str| (t.to_string(), m.to_string(), l.to_string());
    assert_eq!(
        styled("a *b* **c** ***d*** `*e*`"),
        [
            run("a ", "", ""),
            run("b", "e", ""),
            run(" ", "", ""),
            run("c", "s", ""),
            run(" ", "", ""),
            run("d", "es", ""),
            run(" ", "", ""),
            run("*e*", "c", "")
        ]
    );
    assert_eq!(styled("*`a*b`*"), [run("a*b", "ec", "")]);
    assert_eq!(
        styled("[site](https://a.example/x) [**b**](mailto:a@b.example)"),
        [
            run("site", "", "https://a.example/x"),
            run(" ", "", ""),
            run("b", "s", "mailto:a@b.example")
        ]
    );
    for typed in [
        "2 * 3 * 4",
        "snake_case_name",
        "**open",
        "`open",
        "[a](file:///etc/passwd)",
        "[a](javascript:alert(1))",
        "[a](https://)",
        "![pic](https://a.example/p.png)",
        "[a] (b)",
    ] {
        assert_eq!(styled(typed), [run(typed, "", "")], "{typed}");
    }
    assert_eq!(plain(&inline(r"\*a\* \d")), r"*a* \d");
}

#[test]
fn an_answer_over_a_limit_is_shown_whole_as_typed() {
    let items = "- a\n".repeat(MAX_NODES + 1);
    let wide = format!("{}\n{}", "|a".repeat(33), "|-".repeat(33));
    let long = "# a\n".repeat(MAX_BYTES / 4 + 1);
    for text in [items, wide, long] {
        let parsed = parse(&text, &Limits::DEFAULT);
        assert_eq!(parsed.len(), 1);
        assert!(matches!(&parsed[0], TextElement::Paragraph(runs) if plain(runs) == text));
    }
}

#[test]
fn rows_wrap_at_words_and_hang_under_their_mark() {
    assert_eq!(texts("aa bb cc dd", 5.0), ["aa bb", "cc dd"]);
    assert_eq!(texts("abcdefghij kl", 4.0), ["abcd", "efgh", "ij", "kl"]);
    assert_eq!(
        rows("9. aa bb\n10. cc\n    - dd", 7.0),
        [
            ("9. aa".into(), Role::Body, 0.0),
            ("bb".into(), Role::Body, 3.0),
            ("10. cc".into(), Role::Body, 0.0),
            ("\u{2013} dd".into(), Role::Body, 4.0),
        ]
    );
    assert_eq!(
        texts("[site](https://a.example)", 80.0),
        ["site (https://a.example)"]
    );
}

#[test]
fn code_keeps_every_space_and_a_table_repeats_its_headers() {
    let code = "    let x  =  1;\n\n\tend";
    let drawn = rows(&format!("```\n{code}\n```"), 80.0);
    assert!(drawn.iter().all(|(_, role, _)| *role == Role::Code));
    assert_eq!(
        drawn
            .iter()
            .map(|r| r.0.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        code
    );
    assert_eq!(texts("```\nabcdef\n```", 5.0).concat(), "abcdef");
    assert_eq!(
        texts("|n|v|\n|-|-|\n|a|1|\n|b||", 80.0),
        ["n", "a", "v", "1", "", "n", "b", "v", "\u{2014}"]
    );
}

#[test]
fn a_new_width_keeps_the_block_in_view() {
    let doc = ResponseDocument::from_text("# t\naa bb cc dd ee\n\nlast", &Limits::DEFAULT);
    let mut one = |t: &str, _: Role| t.chars().count() as f32;
    let narrow = layout(&doc, 2.0, 2.0, &mut one);
    let wide = layout(&doc, 80.0, 2.0, &mut one);
    for block in 0..3 {
        let row = row_of_block(&narrow, block);
        assert_eq!(block_at_row(&narrow, row), block);
        assert_eq!(block_at_row(&wide, row_of_block(&wide, block)), block);
    }
    assert_eq!(block_at_row(&wide, usize::MAX), 2);
}

#[test]
fn the_preview_drops_marks_but_not_code() {
    assert_eq!(
        excerpt(
            "# Title\n\n> **quoted** `x`\n|a|\n|-|\n```\n# kept\n```",
            80
        ),
        "Title\nquoted x\n|a|\n# kept"
    );
    assert_eq!(excerpt("abcdef", 3), "abc\u{2026}");
    assert_eq!(excerpt("éé", 2), "éé");
    assert_eq!(one_line("a\nb\tc", 80), "a b c");
}

#[test]
fn an_answer_full_of_unclosed_marks_does_not_hang() {
    for piece in [
        "*a ",
        "_a ",
        "**a ",
        "[",
        "[a](",
        "[a](https://b.example",
        "`a ``b ",
        "*a`",
    ] {
        let text = piece.repeat(MAX_BYTES / piece.len());
        let started = Instant::now();
        parse(&text, &Limits::DEFAULT);
        let took = started.elapsed();
        assert!(took < Duration::from_secs(1), "{piece:?} took {took:?}");
    }
}

#[test]
fn a_link_after_unfinished_ones_is_still_a_link() {
    let far = format!("[x](https://a.example/{}", "a".repeat(5000));
    for before in ["[a](", "[a](b [c](d ", "![a](", far.as_str()] {
        let runs = inline(&format!(
            "{before}[one](https://b.example) [two](https://c.example)"
        ));
        let links: Vec<_> = runs.iter().filter_map(|run| run.link.as_deref()).collect();
        assert_eq!(
            links,
            ["https://b.example", "https://c.example"],
            "{before:.20}"
        );
    }
}
