//! The files a redaction has to work on: every PDF in `tests/fixtures/redaction`. Each loses one
//! word, and the result opens, holds the word in no string or stream, and keeps every letter
//! outside the mark selectable where it was. A file dropped into the folder is checked too.

use std::path::{Path, PathBuf};

use super::*;

/// One letter as a page places it.
struct Glyph {
    text: String,
    bounds: PdfRect,
}

fn glyphs(doc: &Document, page: u32) -> Vec<Glyph> {
    let graph = walk_page_graph(doc, "bar", page).expect("the page reads");
    let mut out = Vec::new();
    for island in &graph.islands {
        let letters = island.run.iter().filter(|item| item.glyph.is_some());
        for (item, quad) in letters.zip(&island.quads) {
            if let Some(bounds) = quad_bounds(quad) {
                out.push(Glyph {
                    text: item.text.clone(),
                    bounds,
                });
            }
        }
    }
    out
}

/// The words of a page in reading order, each with the box around it.
fn words(mut glyphs: Vec<Glyph>) -> Vec<(String, PdfRect)> {
    glyphs.sort_by(|a, b| b.bounds.y.total_cmp(&a.bounds.y));
    let mut lines: Vec<Vec<Glyph>> = Vec::new();
    for glyph in glyphs {
        match lines.last_mut() {
            Some(line)
                if (line[0].bounds.y - glyph.bounds.y).abs() < line[0].bounds.height / 2.0 =>
            {
                line.push(glyph)
            }
            _ => lines.push(vec![glyph]),
        }
    }
    let mut words = Vec::new();
    for mut line in lines {
        line.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
        let mut word: Vec<Glyph> = Vec::new();
        for glyph in line {
            let apart = word.last().is_some_and(|last| {
                glyph.bounds.x - (last.bounds.x + last.bounds.width) > last.bounds.height * 0.2
            });
            let space = glyph.text.trim().is_empty();
            if (apart || space) && !word.is_empty() {
                words.push(joined(&word));
                word.clear();
            }
            if !space {
                word.push(glyph);
            }
        }
        if !word.is_empty() {
            words.push(joined(&word));
        }
    }
    words
}

fn joined(word: &[Glyph]) -> (String, PdfRect) {
    let corners: Vec<(f64, f64)> = word
        .iter()
        .flat_map(|g| {
            let b = g.bounds;
            [(b.x, b.y), (b.x + b.width, b.y + b.height)]
        })
        .collect();
    let text = word.iter().map(|g| g.text.as_str()).collect();
    (text, bounds_of(&corners).expect("a word has glyphs"))
}

fn page_string(doc: &Document, page: u32) -> String {
    let mut text: String = glyphs(doc, page).into_iter().map(|g| g.text).collect();
    text.retain(|c| !c.is_whitespace());
    text.to_lowercase()
}

/// Every string the file's dictionaries hold, lower case.
fn written_strings(doc: &Document) -> String {
    fn collect(object: &Object, out: &mut String) {
        match object {
            Object::String(..) => {
                if let Ok(text) = lopdf::decode_text_string(object) {
                    out.push_str(&text.to_lowercase());
                    out.push('\n');
                }
            }
            Object::Array(items) => items.iter().for_each(|item| collect(item, out)),
            Object::Dictionary(dict) => dict.iter().for_each(|(_, value)| collect(value, out)),
            Object::Stream(stream) => stream.dict.iter().for_each(|(_, v)| collect(v, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    doc.objects
        .values()
        .for_each(|object| collect(object, &mut out));
    out
}

/// A word of six or more letters that the whole document shows once, with its page and a mark
/// inside its box. A word with a letter shown nowhere else comes first, so that its font loses a
/// code; then the longest.
fn word_to_redact(doc: &Document) -> (String, RedactMark) {
    let pages: Vec<u32> = doc.get_pages().into_keys().collect();
    let everything: String = pages.iter().map(|page| page_string(doc, *page)).collect();
    // A word a tooltip or a bookmark also holds is refused or removed for that, not for the page.
    let written = written_strings(doc);
    for page in pages {
        let mut found: Vec<(String, PdfRect)> = words(glyphs(doc, page))
            .into_iter()
            .map(|(word, at)| {
                let word = word.trim_matches(|c: char| !c.is_alphabetic());
                (word.to_lowercase(), at)
            })
            .filter(|(word, _)| {
                word.chars().count() >= 6
                    && word.chars().all(char::is_alphabetic)
                    && everything.matches(word.as_str()).count() == 1
                    && !written.contains(word.as_str())
            })
            .collect();
        let alone = |word: &str| {
            word.chars()
                .any(|c| everything.matches(c).count() == word.matches(c).count())
        };
        found.sort_by_key(|(word, _)| std::cmp::Reverse((alone(word), word.len())));
        if let Some((word, at)) = found.into_iter().next() {
            let rect = PdfRect {
                x: at.x + 0.2,
                y: at.y + at.height * 0.2,
                width: at.width - 0.4,
                height: at.height * 0.6,
            };
            return (word, RedactMark { id: 1, page, rect });
        }
    }
    panic!("no word of six letters that is shown once");
}

/// Is `word`, in any case, in a string, name or stream of `bytes`, as it is or in UTF-16?
fn holds(bytes: &[u8], word: &str) -> bool {
    let wide: Vec<u8> = word.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let needles = [word.as_bytes().to_vec(), wide];
    let has = |data: &[u8]| {
        let data = data.to_ascii_lowercase();
        needles
            .iter()
            .any(|needle| data.windows(needle.len()).any(|w| w == needle.as_slice()))
    };
    fn within(object: &Object, has: &dyn Fn(&[u8]) -> bool) -> bool {
        match object {
            Object::String(text, _) => has(text),
            Object::Name(name) => has(name),
            Object::Array(items) => items.iter().any(|o| within(o, has)),
            Object::Dictionary(dict) => dict.iter().any(|(key, o)| has(key) || within(o, has)),
            Object::Stream(stream) => {
                stream.dict.iter().any(|(_, o)| within(o, has))
                    || has(&stream.content)
                    || stream.decompressed_content().is_ok_and(|b| has(&b))
            }
            _ => false,
        }
    }
    let doc = load_pdf(bytes).expect("the result loads");
    let found = doc.objects.values().any(|o| within(o, &has));
    found
}

/// The system renderer draws the first page, on the platform that has one to call.
fn renders(path: &Path, bytes: &[u8]) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("rightkit-pdf-bar-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let name = path.file_stem().expect("a file name");
    let pdf = dir.join(name).with_extension("pdf");
    std::fs::write(&pdf, bytes).unwrap();
    let status = std::process::Command::new("sips")
        .args(["-s", "format", "png"])
        .arg(&pdf)
        .arg("--out")
        .arg(dir.join(name).with_extension("png"))
        .stdout(std::process::Stdio::null())
        .status()
        .expect("sips runs");
    assert!(status.success(), "{}: does not render", path.display());
}

/// A page that is only a picture: a mark in its middle rewrites the picture, and the picture as it
/// was is nowhere in the result.
fn check_picture(path: &Path, source: &[u8], before: &Document) {
    let file = path.display();
    let pictures: Vec<&[u8]> = before
        .objects
        .values()
        .filter_map(|object| match object {
            Object::Stream(stream)
                if stream
                    .dict
                    .get(b"Subtype")
                    .and_then(Object::as_name)
                    .is_ok_and(|name| name == b"Image") =>
            {
                Some(stream.content.as_slice())
            }
            _ => None,
        })
        .collect();
    assert!(!pictures.is_empty(), "{file}: no letter and no picture");
    let mark = RedactMark {
        id: 1,
        page: 1,
        rect: PdfRect {
            x: 200.0,
            y: 300.0,
            width: 200.0,
            height: 100.0,
        },
    };
    let outcome = apply_marks(source, &[mark], &RedactOptions::default())
        .unwrap_or_else(|error| panic!("{file}: {error}"));
    renders(path, &outcome.bytes);
    for picture in pictures {
        let kept = outcome.bytes.windows(picture.len()).any(|w| w == picture);
        assert!(!kept, "{file}: the picture as it was remains");
    }
}

fn check(path: &Path) {
    let file = path.display();
    let source = std::fs::read(path).unwrap();
    let before = load_pdf(&source).expect("the source loads");
    if glyphs(&before, 1).is_empty() {
        return check_picture(path, &source, &before);
    }
    let (word, mark) = word_to_redact(&before);
    let outcome = apply_marks(
        &source,
        std::slice::from_ref(&mark),
        &RedactOptions::default(),
    )
    .unwrap_or_else(|error| panic!("{file}: {error}"));

    let after = load_pdf(&outcome.bytes).expect("the result loads");
    assert_eq!(after.get_pages().len(), before.get_pages().len(), "{file}");
    renders(path, &outcome.bytes);
    assert!(!holds(&outcome.bytes, &word), "{file}: the word remains");

    for page in before.get_pages().into_keys() {
        assert!(
            !page_string(&after, page).contains(&word),
            "{file}: page {page} still reads the word"
        );
        let kept = glyphs(&after, page);
        for glyph in glyphs(&before, page) {
            let outside = page != mark.page || !glyph.bounds.intersects(mark.rect);
            if !outside || glyph.text.trim().is_empty() {
                continue;
            }
            let still = kept.iter().any(|other| {
                other.text == glyph.text
                    && (other.bounds.x - glyph.bounds.x).abs() < 0.1
                    && (other.bounds.y - glyph.bounds.y).abs() < 0.1
            });
            assert!(
                still,
                "{file}: page {page} lost {:?} at {:.1} {:.1}",
                glyph.text, glyph.bounds.x, glyph.bounds.y
            );
        }
    }
}

#[test]
fn every_file_of_the_bar_loses_a_word_and_keeps_the_rest() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/redaction");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .expect("the folder of the bar")
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no file to check");
    for file in files {
        check(&file);
    }
}
