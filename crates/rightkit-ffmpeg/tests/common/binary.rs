//! Shared by this crate's suites: a binary for tests that run a script or a system tool.

use std::path::{Path, PathBuf};

/// A binary for tests that run a script or a system tool through the runner. It implements
/// `FfmpegBinary` itself: the runner only needs the path it runs.
pub struct TestBinary(PathBuf);

impl TestBinary {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }
}

impl rightkit_ffmpeg::FfmpegBinary for TestBinary {
    fn ffmpeg_path(&self) -> &Path {
        &self.0
    }
}
