//! Private, atomically written files addressed by name inside one folder the host chooses.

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

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(name)).ok()
    }

    pub fn write_with(
        &self,
        name: &str,
        write: impl FnOnce(&mut BufWriter<&mut File>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        atomic_write_with(&self.dir.join(name), AtomicOptions::private(), |file| {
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
        match std::fs::remove_file(self.dir.join(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}
