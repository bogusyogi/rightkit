//! Startup failures written to a small rotating text file, for failures that happen before any log
//! runtime exists.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Where and how much the app records.
#[derive(Debug, Clone, Copy)]
pub struct StartupLog {
    pub file_name: &'static str,
    /// A file larger than this is moved to `<file_name>.1` before the next line.
    pub max_bytes: u64,
    /// The most characters of a failure's detail that are kept.
    pub max_line_chars: usize,
}

impl StartupLog {
    /// One line: time, kind and the detail with control characters flattened.
    pub fn format_line(&self, now_ms: u128, kind: &str, detail: &str) -> String {
        let flat: String = detail
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(self.max_line_chars)
            .collect();
        format!("{now_ms} {kind} {}", flat.trim())
    }

    /// Append one line to the file in `dir`.
    pub fn record_in(&self, dir: &Path, kind: &str, detail: &str) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join(self.file_name);
        if fs::metadata(&path).is_ok_and(|meta| meta.len() > self.max_bytes) {
            rightkit_fs::publish_file(&path, &dir.join(format!("{}.1", self.file_name)))
                .map_err(|error| std::io::Error::other(error.to_string()))?;
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(file, "{}", self.format_line(now_ms, kind, detail))
    }

    /// Report the failure on stderr and append it under `root`, when there is one.
    pub fn record(&self, root: Option<PathBuf>, kind: &str, detail: &str) {
        eprintln!("[startup] {kind}: {detail}");
        match root {
            Some(root) => {
                if let Err(error) = self.record_in(&root, kind, detail) {
                    eprintln!("[startup] could not write {}: {error}", self.file_name);
                }
            }
            None => eprintln!("[startup] no state root: {kind} was not recorded to a file"),
        }
    }
}
