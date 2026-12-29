//! Where the local adapters keep their files; the library and descriptors read these too.

use rightkit_local_gen::{
    paths::{self, EnvValues},
    settings, LocalImagePaths,
};
use std::path::{Path, PathBuf};

/// The shared tools root for this OS: where installed local tools (Blender, Wan2GP, Real-ESRGAN)
/// live. It is the parent of any RightKit app's resolved `local` folder (`rightkit_fs::AppDirs`:
/// `%LOCALAPPDATA%`, `~/Library/Application Support`, or the XDG data folder, each joined with the
/// organisation folder), so every app on the machine finds the same tools. The app name only
/// supplies the child that is dropped.
pub fn tools_root() -> Option<std::path::PathBuf> {
    let id = rightkit_fs::AppId::new("RightKit", Some(rightkit_roots::SUITE_DIR_NAME));
    let dirs = rightkit_fs::AppDirs::resolve(id).ok()?;
    Some(dirs.local.parent()?.to_path_buf())
}

/// Matches desktop resolution: env, saved model root, bundled binary, app-data fallback.
pub fn engine_paths() -> LocalImagePaths {
    paths_for(
        &crate::host::app_data_root(),
        &EnvValues::from_process(),
        &exe_dirs(),
    )
}

/// Every local-image path under app data root `root`, resolved by the shared rules in
/// `rightkit_local_gen::paths`. Reads the saved settings; writes nothing.
pub fn paths_for(root: &Path, env: &EnvValues, exe_dirs: &[PathBuf]) -> LocalImagePaths {
    let saved = settings::read(root);
    let content = paths::content_root(env);
    paths::local_image(
        root,
        &content,
        saved.model_root.as_deref().map(Path::new),
        env,
        exe_dirs,
    )
}

/// The folder of this process's executable: where `sd-server` is looked for first.
fn exe_dirs() -> Vec<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .into_iter()
        .collect()
}

const MODELS_LIST: [ModelInfo; 2] = [
    ModelInfo {
        provider: ID,
        model: "wan2gp-t2v",
        kind: Kind::Video,
        label: "Wan2GP text-to-video (your install, free)",
        est_usd: 0.0,
        durations: Durations::range(1, 10, Some(5)),
    },
    ModelInfo {
        provider: ID,
        model: "wan2gp-i2v",
        kind: Kind::Video,
        label: "Wan2GP image-to-video (your install, free)",
        est_usd: 0.0,
        durations: Durations::range(1, 10, Some(5)),
    },
];
const KNOWN_PARAMS: [&str; 6] = [
    "duration",
    "resolution",
    "seed",
    "steps",
    "model_type",
    "image_path",
];
/// Frames per second assumed for the duration to `video_length` conversion (Wan 2.1 family; unverified for other model types).
const FRAMES_PER_SECOND: u32 = 16;
const RUN_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const MONITOR_TICK: Duration = Duration::from_millis(100);
/// Where per-job folders live: `<organisation root>/wan2gp-jobs`.
pub fn wan2gp_jobs_dir() -> Option<PathBuf> {
    tools_root().map(|r| r.join("wan2gp-jobs"))
}
