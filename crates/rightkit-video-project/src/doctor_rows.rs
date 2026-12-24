//! The doctor rows of an engine that edits video: its data folder, its bundled resources, the
//! approved ffmpeg and HDR conversion. The words the person reads come from the app.

use std::path::Path;

use rightkit_color::FilterCapabilities;
use rightkit_doctor::probe;
use rightkit_doctor::row::Row;

use crate::MediaTools;

/// The app's words for the rows.
#[derive(Debug, Clone, Copy)]
pub struct DoctorText<'a> {
    /// Follows the data folder when it can be written: `<folder> <this>`.
    pub data_dir_writable: &'a str,
    /// Leads the system's error when it cannot: `<this>: <error>`.
    pub data_dir_unwritable: &'a str,
    pub no_resource_dir: &'a str,
    pub ffmpeg_missing: &'a str,
    pub hdr_available: &'a str,
    pub hdr_unavailable: &'a str,
}

/// `data_dir` (the one required row), `resource_dir`, `editing_ffmpeg` and, when the tools
/// resolve, `hdr_to_sdr`. `probe_tag` names the file written and removed to test the data folder.
pub fn video_rows(
    os: &str,
    data_dir: &Path,
    probe_tag: &str,
    resource_dir: Option<&Path>,
    text: &DoctorText<'_>,
) -> Vec<Row> {
    let data = Row::from_result(
        "data_dir",
        true,
        probe::parent_writable(data_dir, probe_tag)
            .map(|()| format!("{} {}", data_dir.display(), text.data_dir_writable))
            .map_err(|e| format!("{}: {e}", text.data_dir_unwritable)),
    );
    let resources = match resource_dir {
        Some(dir) => Row::ok("resource_dir", false, dir.display().to_string()),
        None => Row::new("resource_dir", false, "missing", text.no_resource_dir),
    };
    let ffmpeg = if os == "windows" {
        "runtime/ffmpeg.exe"
    } else {
        "runtime/ffmpeg"
    };
    let editing = match resource_dir.map(|dir| dir.join(ffmpeg)) {
        // Present is not enough: the bundled tools must be the builds RightKit approves.
        Some(path) if path.is_file() => match MediaTools::resolve(resource_dir) {
            Ok(_) => Row::ok("editing_ffmpeg", false, path.display().to_string()),
            Err(e) => Row::new("editing_ffmpeg", false, "unapproved", e.to_string()),
        },
        _ => Row::new("editing_ffmpeg", false, "missing", text.ffmpeg_missing),
    };
    let mut rows = vec![data, resources, editing];

    // Optional: HDR sources need zscale and tonemap, which not every bundled ffmpeg has.
    // Absent when ffmpeg cannot be resolved (editing_ffmpeg already says why).
    if let Ok(tools) = MediaTools::resolve(resource_dir) {
        let available = FilterCapabilities::probe_cached(&tools.ffmpeg)
            .map(|c| c.hdr_to_sdr_available())
            .unwrap_or(false);
        rows.push(if available {
            Row::ok("hdr_to_sdr", false, text.hdr_available)
        } else {
            Row::new("hdr_to_sdr", false, "unavailable", text.hdr_unavailable)
        });
    }
    rows
}
