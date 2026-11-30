//! Windows Search name query with the whole-disk answer filter, moved from Pulse
//! (`engine/src/disk_index.rs`, bogusyogi/pulse#643). The query, over-fetch, extension filter and
//! scope fallback are the caller's old `search_with`; the settings flags that gate a whole-disk
//! search stay with the caller, which passes the loaded exclude list and the ignore file's name.
//! Off Windows the query reports `Unsupported`, so `search_found` returns `None`.

use crate::policy::extension_is;
use crate::{search_names as windows_search_names, windows_search_status};
use crate::{EntryKind, SearchOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

/// One name hit, in the shape a caller maps to its own row.
pub struct NameFound {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub bytes: u64,
}

/// Windows Search name query. `whole` is the whole-disk filter (fixed drives only, excludes), or
/// `None` for a scoped or launcher query. `None` (the caller's own scan answers) when the query is
/// empty, Windows Search does not answer, or it does not cover `scope`.
pub fn search_found(
    query: &str,
    limit: usize,
    exts: &[String],
    scope: Option<&Path>,
    whole: Option<&WholeDiskFilter>,
) -> Option<Vec<NameFound>> {
    if query.trim().is_empty() {
        return None;
    }
    // The extension and whole-disk filters are applied here: over-fetch when one is set.
    let fetch = if exts.is_empty() && whole.is_none() {
        limit
    } else {
        (limit * 8).min(8000)
    };
    let opts = SearchOptions {
        limit: fetch,
        scope: scope.map(Path::to_path_buf),
    };
    let hits = windows_search_names(query, &opts).ok()?;
    let mut found: Vec<NameFound> = hits
        .into_iter()
        .filter_map(|hit| {
            let item = hit.hit.item;
            if whole.is_some_and(|f| !f.allows(&item.path)) {
                return None;
            }
            let name = item.name.to_string_lossy().into_owned();
            let is_dir = item.kind == EntryKind::Dir;
            if !exts.is_empty() && (is_dir || !extension_is(&name, exts)) {
                return None;
            }
            Some(NameFound {
                path: item.path,
                name,
                is_dir,
                bytes: item.size.logical,
            })
        })
        .collect();
    // Windows Search answers only for the folders it indexes. An empty answer for a folder it
    // does not cover is no answer, so the saved scan takes over.
    if found.is_empty()
        && scope.is_some_and(|s| windows_search_status(Some(s)).scope_indexed != Some(true))
    {
        return None;
    }
    found.truncate(limit);
    Some(found)
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
}
#[cfg(windows)]
const DRIVE_FIXED: u32 = 3;

const DEFAULTS: &[&str] = &[
    "target",
    "node_modules",
    ".git/objects",
    "build",
    "dist",
    ".cache",
    "__pycache__",
    "venv",
    ".venv",
    "AppData/Local/Temp",
    "$Recycle.Bin",
    "System Volume Information",
    ".rightkit-managed",
    ".rustright",
    ".build-home",
];

/// The whole-disk answer filter: fixed drives only, an exclude list (the Windows defaults when the
/// caller has none) and each fixed drive root's ignore file, matched on path components.
pub struct WholeDiskFilter {
    fixed: Vec<char>,
    patterns: Vec<Vec<String>>,
}

fn glob(pat: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) => (0..=t.len()).any(|i| go(rest, &t[i..])),
            Some((c, rest)) => t.first().is_some_and(|x| *c == '?' || x == c) && go(rest, &t[1..]),
        }
    }
    let p: Vec<char> = pat.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    go(&p, &t)
}

fn split(line: &str) -> Vec<String> {
    line.replace('\\', "/")
        .split('/')
        .filter(|s| !s.is_empty() && *s != "**")
        .map(str::to_string)
        .collect()
}

impl WholeDiskFilter {
    /// `excludes` is the caller's saved exclude list (`None`: the defaults). `ignore_file` is the
    /// name of the file read from each fixed drive root (Pulse: `.pulseignore`).
    pub fn load(excludes: Option<Vec<String>>, ignore_file: &str) -> WholeDiskFilter {
        let mut lines: Vec<String> = match excludes {
            Some(list) => list.iter().map(|s| s.trim().to_string()).collect(),
            None => DEFAULTS.iter().map(|s| (*s).to_string()).collect(),
        };
        let fixed = fixed_drives();
        for d in &fixed {
            let path = format!("{d}:\\{ignore_file}");
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > 256 * 1024 {
                continue;
            }
            let mut text = String::new();
            if std::fs::File::open(&path)
                .and_then(|f| f.take(256 * 1024).read_to_string(&mut text))
                .is_ok()
            {
                lines.extend(
                    text.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
                        .map(str::to_string),
                );
            }
        }
        let patterns = lines
            .iter()
            .map(|l| split(l))
            .filter(|p| !p.is_empty())
            .collect();
        WholeDiskFilter { fixed, patterns }
    }

    /// Whether a hit on a fixed drive is not under an excluded folder.
    pub fn allows(&self, path: &Path) -> bool {
        let text = path.to_string_lossy().replace('\\', "/");
        let mut parts = text.split('/').filter(|s| !s.is_empty());
        let Some(first) = parts.next() else {
            return false;
        };
        let drive = first.strip_suffix(':').and_then(|d| d.chars().next());
        if !drive.is_some_and(|d| self.fixed.contains(&d.to_ascii_uppercase())) {
            return false;
        }
        let comps: Vec<&str> = parts.collect();
        // The hit's own name is what the user asked for: only its parents exclude it.
        let dirs = &comps[..comps.len().saturating_sub(1)];
        !self.patterns.iter().any(|pat| {
            dirs.len() >= pat.len()
                && (0..=dirs.len() - pat.len())
                    .any(|i| pat.iter().zip(&dirs[i..]).all(|(p, c)| glob(p, c)))
        })
    }
}

#[cfg(windows)]
fn fixed_drives() -> Vec<char> {
    ('A'..='Z')
        .filter(|d| {
            let root: Vec<u16> = format!("{d}:\\\0").encode_utf16().collect();
            // SAFETY: a NUL-terminated wide string that outlives the call.
            unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
        })
        .collect()
}

#[cfg(not(windows))]
fn fixed_drives() -> Vec<char> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(fixed: &[char], lines: &[&str]) -> WholeDiskFilter {
        WholeDiskFilter {
            fixed: fixed.to_vec(),
            patterns: lines.iter().map(|l| split(l)).collect(),
        }
    }

    #[test]
    fn only_parents_on_fixed_drives_exclude() {
        let f = filter(
            &['C'],
            &[
                "node_modules",
                ".git/objects",
                "AppData/Local/Temp",
                "*.tmp",
            ],
        );
        assert!(f.allows(Path::new(r"C:\Users\a\report.pdf")));
        // The hit's own name never excludes it.
        assert!(f.allows(Path::new(r"C:\Users\a\node_modules")));
        assert!(!f.allows(Path::new(r"C:\Users\a\node_modules\x\index.js")));
        assert!(!f.allows(Path::new(r"c:\repo\.git\objects\ab\cd")));
        assert!(f.allows(Path::new(r"C:\repo\.git\config")));
        assert!(!f.allows(Path::new(r"C:\Users\a\AppData\Local\Temp\x.log")));
        assert!(!f.allows(Path::new(r"C:\work\cache.tmp\file")));
        // Not a fixed drive, or no drive at all.
        assert!(!f.allows(Path::new(r"D:\Users\a\report.pdf")));
        assert!(!f.allows(Path::new(r"\server\share\report.pdf")));
    }

    #[test]
    fn glob_is_case_insensitive_with_star_and_question() {
        assert!(glob("Node_Modules", "node_modules"));
        assert!(glob("*.tm?", "cache.TMP"));
        assert!(!glob("build", "builds"));
    }
}
