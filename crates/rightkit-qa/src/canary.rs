//! Secret canaries for leak journeys. A canary is made at run time from the clock, the process id and a counter, so no
//! literal secret exists in the source and no two runs share one. It is searched for in bytes (UTF-8 and UTF-16LE), and
//! it has no `Debug` or `Display`, so a failure message can name a file but never print the value.
//!
//! Every search fails closed: an unreadable entry, an empty surface, an unfollowed link, and an incomplete or truncated
//! window read are all errors, never a silent pass.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::owner::{DomReply, Locator, OwnerApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

pub struct Canary {
    pub text: String,
    utf8: Vec<u8>,
    utf16: Vec<u8>,
}

impl Canary {
    /// A new synthetic secret, `<prefix>-<label>-<32 hex digits>`. Neither `prefix` nor `label` is secret; `label` names
    /// the surface the canary is typed into.
    pub fn new(prefix: &str, label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let a = mix(nanos ^ u64::from(std::process::id()).rotate_left(32));
        let b = mix(a ^ count);
        Self::from_text(&format!("{prefix}-{label}-{a:016x}{b:016x}"))
    }

    /// A canary for text the test already holds, such as a key the app showed. The text is copied and never printed.
    pub fn from_text(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            utf8: text.as_bytes().to_vec(),
            utf16: text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        }
    }

    /// True when the canary appears in `bytes`, as UTF-8 or as UTF-16LE.
    pub fn found_in(&self, bytes: &[u8]) -> bool {
        contains(bytes, &self.utf8) || contains(bytes, &self.utf16)
    }

    /// True when the canary appears in text that the window, the accessibility tree or a reply shows.
    pub fn text_in(&self, text: &str) -> bool {
        text.contains(self.text.as_str())
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// True when any canary appears in `text`. Only a yes or no leaves this function.
pub fn any_in(canaries: &[&Canary], text: &str) -> bool {
    canaries.iter().any(|found| found.text_in(text))
}

#[derive(Debug, Default)]
pub struct Scan {
    pub files: usize,
    /// Symbolic links are not followed; a non-zero count means part of the tree was not searched.
    pub skipped_links: usize,
    /// Paths of files that contain the canary. Paths are not secret.
    pub hits: Vec<PathBuf>,
}

/// Search every file under `root` (or `root` itself when it is a file). A missing or unreadable entry is an error.
pub fn scan_tree(root: &Path, canary: &Canary) -> Result<Scan, String> {
    let mut scan = Scan::default();
    walk(root, canary, &mut scan)?;
    Ok(scan)
}

fn walk(path: &Path, canary: &Canary, scan: &mut Scan) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|error| format!("stat {}: {error}", path.display()))?;
    if meta.file_type().is_symlink() {
        scan.skipped_links += 1;
        return Ok(());
    }
    if meta.is_dir() {
        let entries =
            std::fs::read_dir(path).map_err(|error| format!("list {}: {error}", path.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("list {}: {error}", path.display()))?;
            walk(&entry.path(), canary, scan)?;
        }
        return Ok(());
    }
    if meta.is_file() {
        let bytes =
            std::fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))?;
        scan.files += 1;
        if canary.found_in(&bytes) {
            scan.hits.push(path.to_path_buf());
        }
    }
    Ok(())
}

/// Searches one surface (a file or a folder) for every canary. A missing or empty surface is an error, so nothing passes
/// unsearched.
pub fn scan_surface(surface: &str, path: &Path, canaries: &[&Canary]) -> Result<(), String> {
    for found in canaries {
        let scan =
            scan_tree(path, found).map_err(|error| format!("scan the {surface}: {error}"))?;
        if scan.files == 0 {
            return Err(format!(
                "the {surface} holds no files, so nothing was searched"
            ));
        }
        if scan.skipped_links > 0 {
            return Err(format!(
                "the {surface} holds {} symbolic links that were not followed",
                scan.skipped_links
            ));
        }
        if !scan.hits.is_empty() {
            let names: Vec<String> = scan
                .hits
                .iter()
                .map(|hit| hit.display().to_string())
                .collect();
            return Err(format!(
                "a secret is in the {surface}: {}",
                names.join(", ")
            ));
        }
    }
    Ok(())
}

/// The text, attributes and value of every element in `reply`. An incomplete or truncated read is an error.
fn element_values(reply: &DomReply) -> Result<Vec<String>, String> {
    if reply.matches.len() as u64 != reply.count {
        return Err(format!(
            "the window read is incomplete: {} of {} elements came back",
            reply.matches.len(),
            reply.count
        ));
    }
    let mut values = Vec::with_capacity(reply.matches.len() * 3);
    for found in &reply.matches {
        if found.truncated {
            return Err(
                "an element's text was truncated, so the window was not fully read".to_owned(),
            );
        }
        values.push(found.text.clone());
        values.push(found.attrs.to_string());
        if let Some(value) = &found.state.value {
            values.push(value.to_string());
        }
    }
    Ok(values)
}

/// The window, read three ways (page text, every element's text, attributes and value, and the accessibility tree),
/// searched for every canary.
pub fn window_clean(owner: &OwnerApp, canaries: &[&Canary]) -> Result<(), String> {
    let page = owner
        .dom(&Locator::css("body"), false, None)
        .map_err(|error| format!("read the page text: {error}"))?;
    if page
        .matches
        .iter()
        .any(|found| any_in(canaries, &found.text))
    {
        return Err("a secret is in the window text".to_owned());
    }
    let all = owner
        .dom(&Locator::css("*"), true, None)
        .map_err(|error| format!("read every element in the window: {error}"))?;
    if element_values(&all)?
        .iter()
        .any(|value| any_in(canaries, value))
    {
        return Err("a secret is in the window: an element's text, attribute or value".to_owned());
    }
    let tree = owner
        .ax(None, None)
        .map_err(|error| format!("read the accessibility tree: {error}"))?;
    if tree.truncated {
        return Err("the accessibility tree was truncated, so it was not fully read".to_owned());
    }
    let ax_text = format!("{} {}", tree.tree, Value::Array(tree.nodes));
    if any_in(canaries, &ax_text) {
        return Err("a secret is in the accessibility tree".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::DomMatch;

    fn scratch(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rightkit-canary-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn canaries_differ_and_are_found_as_utf8_and_utf16le() {
        let one = Canary::new("qa", "one");
        let two = Canary::new("qa", "one");
        assert!(one.text.starts_with("qa-one-"));
        assert_ne!(one.text, two.text);
        let wide: Vec<u8> = one.text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(one.found_in(format!("x{}y", one.text).as_bytes()));
        assert!(one.found_in(&wide));
        assert!(!two.found_in(&wide));
    }

    #[test]
    fn a_surface_passes_only_when_it_was_searched_and_is_clean() {
        let dir = scratch("surface");
        let canary = Canary::new("qa", "file");
        let empty = scan_surface("folder", &dir, &[&canary]).unwrap_err();
        assert!(empty.contains("holds no files"), "{empty}");
        std::fs::write(dir.join("clean.log"), "nothing here").unwrap();
        scan_surface("folder", &dir, &[&canary]).unwrap();
        std::fs::write(dir.join("leak.log"), &canary.text).unwrap();
        let hit = scan_surface("folder", &dir, &[&canary]).unwrap_err();
        assert!(
            hit.contains("leak.log") && !hit.contains(&canary.text),
            "{hit}"
        );
        assert!(scan_surface("folder", &dir.join("absent"), &[&canary]).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_unfollowed_link_fails_the_surface() {
        let dir = scratch("link");
        std::fs::write(dir.join("clean.log"), "nothing here").unwrap();
        std::os::unix::fs::symlink(dir.join("clean.log"), dir.join("link")).unwrap();
        let canary = Canary::new("qa", "link");
        let error = scan_surface("folder", &dir, &[&canary]).unwrap_err();
        assert!(error.contains("symbolic links"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_incomplete_or_truncated_window_read_is_refused() {
        let incomplete = DomReply {
            count: 2,
            matches: vec![DomMatch::default()],
        };
        assert!(element_values(&incomplete).is_err());
        let truncated = DomReply {
            count: 1,
            matches: vec![DomMatch {
                truncated: true,
                ..DomMatch::default()
            }],
        };
        assert!(element_values(&truncated).is_err());
    }
}
