//! ffmpeg/ffprobe resolution. Only the engine bundle's `<resource_dir>/runtime/`
//! is ever used. Test-mode builds additionally honour `CUTRIGHT_FFMPEG` /
//! `CUTRIGHT_FFPROBE` so development can run before the editing ffmpeg is
//! bundled; release builds compile that path out.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_ffmpeg as rk;

use crate::error::ProjectError;

/// Bundled title font, relative to the engine's resource folder.
pub const TITLE_FONT_RELATIVE_PATH: &str = "runtime/fonts/JetBrainsMono-Regular.ttf";

/// The title font under `resource_dir`, when it is there.
pub fn bundled_title_font(resource_dir: &Path) -> Option<PathBuf> {
    Some(resource_dir.join(TITLE_FONT_RELATIVE_PATH)).filter(|p| p.is_file())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// Bounds catalog verification and its build probe.
pub(crate) const VERIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Bounds the encoder listing and the hardware qualification encode.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Refuses a bundled tool that is not the build RightKit approves.
fn require_approved(path: &Path) -> Result<(), ProjectError> {
    use rightkit_ffmpeg as rk;
    let result = if path.file_stem().is_some_and(|stem| stem == "ffprobe") {
        rk::verify_ffprobe_handle(path, rk::DECODE_VARIANT, VERIFY_TIMEOUT).map(|_| ())
    } else {
        rk::verify_ffmpeg_handle(path, rk::EXPORT_ASS_ZIMG_VARIANT, VERIFY_TIMEOUT)
            .or_else(|_| rk::verify_ffmpeg_handle(path, rk::EXPORT_ASS_VARIANT, VERIFY_TIMEOUT))
            .map(|_| ())
    };
    result.map_err(|e| {
        ProjectError::MediaToolMissing(format!("{} is not an approved build: {e}", path.display()))
    })
}

impl MediaTools {
    /// The catalog-verified (or, in a development build, development) ffmpeg handle.
    pub(crate) fn ffmpeg_handle(&self) -> Result<rk::FfmpegHandle, ProjectError> {
        rk::verify_ffmpeg_handle(&self.ffmpeg, rk::EXPORT_ASS_ZIMG_VARIANT, VERIFY_TIMEOUT)
            .or_else(|_| {
                rk::verify_ffmpeg_handle(&self.ffmpeg, rk::EXPORT_ASS_VARIANT, VERIFY_TIMEOUT)
            })
            .map_err(|e| ProjectError::MediaToolMissing(e.to_string()))
    }

    /// The near-lossless intermediate encode for `format` on this machine, chosen by
    /// RightKit's platform policy.
    pub fn intermediate(
        &self,
        format: rk::encoders::IntermediateFormat,
    ) -> Result<rk::encoders::IntermediateEncode, ProjectError> {
        let binary = self.ffmpeg_handle()?;
        Ok(rk::encoders::intermediate_for(
            &binary,
            format,
            PROBE_TIMEOUT,
            &rk::CancellationToken::new(),
        )?)
    }

    /// Resolves both tools from the bundle. A bundled tool must be the LGPL build RightKit's
    /// catalog approves on every host.
    pub fn resolve(resource_dir: Option<&Path>) -> Result<Self, ProjectError> {
        let tools = Self {
            ffmpeg: pick("ffmpeg", resource_dir)?,
            ffprobe: pick("ffprobe", resource_dir)?,
        };
        // Every host verifies: the shipped app is LGPL catalog builds only, so a bundled file that is not
        // the approved build (a GPL or system ffmpeg dropped into `runtime/`) is refused here, never run.
        require_approved(&tools.ffmpeg)?;
        require_approved(&tools.ffprobe)?;
        Ok(tools)
    }
}

fn pick(name: &str, resource_dir: Option<&Path>) -> Result<PathBuf, ProjectError> {
    let dir = resource_dir.ok_or_else(|| {
        ProjectError::MediaToolMissing(format!(
            "{name} not found: the engine is not running from an app bundle"
        ))
    })?;
    let path = dir
        .join("runtime")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if path.is_file() {
        Ok(path)
    } else {
        Err(ProjectError::MediaToolMissing(format!(
            "{name} not found at {}",
            path.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"").unwrap();
    }

    #[test]
    fn a_tool_is_picked_from_the_bundle_runtime_folder() {
        let d = tempfile::tempdir().unwrap();
        let bundled = d
            .path()
            .join(format!("runtime/ffmpeg{}", std::env::consts::EXE_SUFFIX));
        touch(&bundled);
        assert_eq!(pick("ffmpeg", Some(d.path())).unwrap(), bundled);
    }

    #[test]
    fn a_bundled_file_that_is_not_the_approved_build_is_refused() {
        let d = tempfile::tempdir().unwrap();
        for name in ["ffmpeg", "ffprobe"] {
            touch(
                &d.path()
                    .join(format!("runtime/{name}{}", std::env::consts::EXE_SUFFIX)),
            );
        }
        let e = MediaTools::resolve(Some(d.path())).unwrap_err();
        assert_eq!(e.code(), "media_tool_missing");
        assert!(e.to_string().contains("is not an approved build"), "{e}");
    }

    #[test]
    fn missing_tool_is_typed() {
        let d = tempfile::tempdir().unwrap();
        for bundle in [Some(d.path()), None] {
            let e = MediaTools::resolve(bundle).unwrap_err();
            assert_eq!(e.code(), "media_tool_missing");
        }
    }
}
