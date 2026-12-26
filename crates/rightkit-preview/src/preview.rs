//! What the page may ask the player to open, checked and built. The page chooses a path and a
//! size; the tools, the title font and the right to read the path come from the host.

use std::path::{Path, PathBuf};

use rightkit_compose::native::OutputSpec;
use rightkit_video_project::tools::bundled_title_font;
use rightkit_video_project::MediaTools;
use serde_json::Value;

use crate::error::{bad, internal, PreviewError};
use crate::finishing::{parse_finishing, Finishing};
use crate::grants::{Ask, MediaGrants};
use crate::playback::Playback;
use crate::session::{open_file, open_project_with};

/// The app's `colour.chain` reply for a project folder.
pub type ColourChains = Box<dyn Fn(&Path) -> Result<Value, String> + Send + Sync>;

pub struct PreviewConfig {
    /// The bundle's resource folder (`runtime/ffmpeg` and `runtime/fonts` live under it).
    pub bundle_resource_dir: Option<PathBuf>,
    /// A development checkout's staged runtime, used by the player when the bundle carries none.
    pub development_resource_dir: Option<PathBuf>,
    /// Folder for compatibility copies.
    pub playback_cache_dir: PathBuf,
    /// File in an existing app data folder where folders the person said yes to are remembered.
    pub access_record: PathBuf,
    /// Folders every run may reveal and play.
    pub app_roots: Vec<PathBuf>,
    /// The folder the app makes its projects in; projects under it need no question.
    pub project_home: PathBuf,
    /// The question for any other project folder, in the app's words.
    pub ask: Ask,
    pub colour_chains: ColourChains,
    /// Receives the reason when a preview falls back to ungraded.
    pub log: fn(&str),
}

/// The page's `params` for `playback_open`.
#[derive(serde::Deserialize)]
pub struct OpenRequest {
    dir: Option<String>,
    file: Option<String>,
    /// Output size for timeline playback; defaults to the YouTube preset.
    width: Option<u32>,
    height: Option<u32>,
}

pub struct Preview {
    playback: Playback,
    grants: MediaGrants,
    bundle_resource_dir: Option<PathBuf>,
    development_resource_dir: Option<PathBuf>,
    colour_chains: ColourChains,
    log: fn(&str),
}

impl Preview {
    pub fn new(config: PreviewConfig) -> Result<Self, PreviewError> {
        let grants = MediaGrants::new(
            config.access_record,
            &config.app_roots,
            config.project_home,
            config.ask,
        )
        .map_err(internal)?;
        Ok(Self {
            playback: Playback::default(),
            grants,
            bundle_resource_dir: config.bundle_resource_dir,
            development_resource_dir: config.development_resource_dir,
            colour_chains: config.colour_chains,
            log: config.log,
        })
    }

    pub fn playback(&self) -> &Playback {
        &self.playback
    }

    pub fn grants(&self) -> &MediaGrants {
        &self.grants
    }

    /// Opens what the page named and returns the session's status. `given` says whether the
    /// person already gave that path to this run; see [`MediaGrants::admits`].
    pub fn open(
        &self,
        request: OpenRequest,
        given: impl Fn(&Path) -> bool,
    ) -> Result<Value, PreviewError> {
        // Taken before the slow work, so what is asked for meanwhile wins.
        let ticket = self.playback.ticket();
        let session = if let Some(dir) = request.dir {
            let dir = Path::new(&dir);
            self.require(dir, given(dir))?;
            let (w, h) = (
                request.width.unwrap_or(1920),
                request.height.unwrap_or(1080),
            );
            let (tools, font) = self.tools()?;
            open_project_with(
                dir,
                &tools,
                font.as_deref(),
                OutputSpec::full(w, h),
                &self.finishing(dir),
            )?
        } else if let Some(file) = request.file {
            let file = Path::new(&file);
            self.require(file, given(file))?;
            let (tools, font) = self.tools()?;
            open_file(file, &tools, font.as_deref())?
        } else {
            return Err(bad("playback_open needs `dir` or `file`"));
        };
        self.playback.open(ticket, session)
    }

    /// Rebuilds the open timeline session with freshly fetched colour chains; see
    /// [`Playback::refresh`].
    pub fn refresh(&self, dir: &Path, given: bool) -> Result<Value, PreviewError> {
        self.require(dir, given)?;
        self.playback.refresh(|output| {
            let (tools, font) = self.tools()?;
            open_project_with(dir, &tools, font.as_deref(), output, &self.finishing(dir))
        })
    }

    fn require(&self, path: &Path, given: bool) -> Result<(), PreviewError> {
        if self.grants.admits(path, given) {
            Ok(())
        } else {
            Err(PreviewError::refused(&path.display().to_string()))
        }
    }

    /// The tools in the host's staged runtime (bundled, or else the development one) and its
    /// title font.
    fn tools(&self) -> Result<(MediaTools, Option<PathBuf>), PreviewError> {
        let resource_dir = [&self.bundle_resource_dir, &self.development_resource_dir]
            .into_iter()
            .flatten()
            .find(|dir| has_ffmpeg(dir));
        let tools = MediaTools::resolve(resource_dir.map(PathBuf::as_path)).map_err(internal)?;
        Ok((tools, resource_dir.and_then(|dir| bundled_title_font(dir))))
    }

    /// The preview must not break because finishing could not be computed, so any failure is
    /// logged and yields an empty map.
    fn finishing(&self, dir: &Path) -> Finishing {
        match (self.colour_chains)(dir).and_then(|reply| parse_finishing(&reply)) {
            Ok(finishing) => finishing,
            Err(e) => {
                let line =
                    format!("preview colour finishing unavailable, previewing ungraded: {e}");
                eprintln!("{line}");
                (self.log)(&line);
                Finishing::new()
            }
        }
    }
}

/// Whether `resource_dir` carries the bundled ffmpeg under the name this platform gives it.
fn has_ffmpeg(resource_dir: &Path) -> bool {
    resource_dir
        .join("runtime")
        .join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX))
        .is_file()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::{OpenRequest, Preview, PreviewConfig};
    use crate::grants::tests::project_over_media;

    /// A host with no staged runtime, whose person refuses every question.
    fn preview(tmp: &Path) -> Preview {
        Preview::new(PreviewConfig {
            bundle_resource_dir: Some(tmp.join("bundle")),
            development_resource_dir: None,
            playback_cache_dir: tmp.join("cache"),
            access_record: tmp.join("record.json"),
            app_roots: Vec::new(),
            project_home: tmp.join("home"),
            ask: Box::new(|_| false),
            colour_chains: Box::new(|_| Err("no engine".into())),
            log: |_| {},
        })
        .unwrap()
    }

    fn request(params: serde_json::Value) -> OpenRequest {
        serde_json::from_value(params).unwrap()
    }

    #[test]
    fn opening_and_refreshing_need_the_same_right_as_a_grant() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("someone");
        project_over_media(&dir);
        let preview = preview(tmp.path());
        for params in [
            json!({ "dir": dir }),
            json!({ "file": dir.join("take.mp4") }),
        ] {
            let error = preview.open(request(params), |_| false).unwrap_err();
            assert_eq!(error.code, "not_allowed");
        }
        assert_eq!(
            preview.refresh(&dir, false).unwrap_err().code,
            "not_allowed"
        );
    }

    #[test]
    fn the_page_cannot_name_the_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let planted = tmp.path().join("planted");
        std::fs::create_dir_all(planted.join("runtime")).unwrap();
        let ffmpeg = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
        std::fs::write(planted.join("runtime").join(ffmpeg), "not ffmpeg").unwrap();
        let file = tmp.path().join("take.mp4");
        std::fs::write(&file, "video").unwrap();
        let params = json!({ "file": file, "tools_dir": planted, "toolsDir": planted });
        let error = preview(tmp.path())
            .open(request(params), |_| true)
            .unwrap_err();
        assert!(error.message.contains("not running from an app bundle"));
    }
}
