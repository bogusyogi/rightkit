use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const SWEEP_AGE: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone)]
pub struct RecordingFolder {
    dir: PathBuf,
}

impl RecordingFolder {
    pub fn system(folder_name: &str) -> io::Result<Self> {
        Self::under(&std::env::temp_dir(), folder_name)
    }

    pub fn under(parent: &Path, folder_name: &str) -> io::Result<Self> {
        let dir = parent.join(folder_name);
        fs::create_dir_all(&dir)?;
        restrict_dir(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn write_wav(
        &self,
        request_id: &str,
        samples: &[f32],
        sample_rate: u32,
    ) -> io::Result<PathBuf> {
        let name: String = request_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        if name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty request id",
            ));
        }
        let path = self.dir.join(format!("{name}.wav"));
        rightkit_audio::wav::write_wav_mono_i16(&path, sample_rate, samples)
            .map_err(|e| io::Error::other(e.to_string()))?;
        restrict_file(&path)?;
        Ok(path)
    }

    pub fn remove(&self, path: &Path) {
        if path.parent() == Some(self.dir.as_path()) {
            if let Err(error) = fs::remove_file(path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("[voice] remove_file failed and was ignored: {error:?}");
                }
            }
        }
    }

    pub fn sweep(&self, older_than: Duration, owned: &HashSet<PathBuf>) -> usize {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return 0;
        };
        let now = SystemTime::now();
        let mut removed = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            if owned.contains(&path) {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age >= older_than);
            if old && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    pub fn files(&self) -> Vec<PathBuf> {
        fs::read_dir(&self.dir)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }
}

#[cfg(unix)]
fn restrict_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn restrict_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) -> io::Result<()> {
    Ok(())
}
