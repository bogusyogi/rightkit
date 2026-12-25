//! Private, atomically written files addressed by name inside one folder the host chooses.
//! A name is one plain path component; any other is refused, so no name leaves the folder.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use crate::{atomic_write_with, AtomicOptions, FsError};

pub struct NamedFiles {
    dir: PathBuf,
}

impl NamedFiles {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The path of `name`, refused when it is not one plain component.
    fn path(&self, name: &str) -> std::io::Result<PathBuf> {
        let plain = !matches!(name, "" | "." | "..")
            && !name.contains(['/', '\0'])
            && !(cfg!(windows) && crate::names::is_unsafe_windows_component(name));
        if plain {
            Ok(self.dir.join(name))
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                FsError::BadName(name.to_string()),
            ))
        }
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(name).ok()?).ok()
    }

    pub fn write_with(
        &self,
        name: &str,
        write: impl FnOnce(&mut BufWriter<&mut File>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let path = self.path(name)?;
        std::fs::create_dir_all(&self.dir)?;
        atomic_write_with(&path, AtomicOptions::private(), |file| {
            let mut out = BufWriter::with_capacity(1 << 20, file);
            write(&mut out)?;
            out.flush()
        })
        .map_err(|error| match error {
            FsError::Io { source, .. } => source,
            other => std::io::Error::other(other),
        })
    }

    pub fn write(&self, name: &str, body: &[u8]) -> std::io::Result<()> {
        self.write_with(name, |out| out.write_all(body))
    }

    /// Writes only when the file does not already hold exactly `body`.
    pub fn write_if_changed(&self, name: &str, body: &[u8]) -> std::io::Result<()> {
        if self.read(name).as_deref() == Some(body) {
            return Ok(());
        }
        self.write(name, body)
    }

    /// A missing file is not an error.
    pub fn remove(&self, name: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.path(name)?) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NamedFiles;
    use std::io::ErrorKind;

    #[test]
    fn a_name_cannot_leave_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside");
        std::fs::write(&outside, b"kept").unwrap();
        let files = NamedFiles::new(root.path().join("inner"));
        files.write("state.json", b"one").unwrap();
        assert_eq!(files.read("state.json").as_deref(), Some(&b"one"[..]));

        let absolute = outside.to_str().unwrap();
        for name in ["../outside", absolute, "", ".", "..", "sub/file", "a\0b"] {
            assert_eq!(files.read(name), None, "{name:?}");
            let refused = [
                files.write(name, b"no"),
                files.write_if_changed(name, b"no"),
                files.remove(name),
            ];
            for result in refused {
                assert_eq!(
                    result.unwrap_err().kind(),
                    ErrorKind::InvalidInput,
                    "{name:?}"
                );
            }
        }
        assert_eq!(std::fs::read(&outside).unwrap(), b"kept");
    }
}
