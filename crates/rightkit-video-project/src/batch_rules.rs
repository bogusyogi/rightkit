//! Rules of `batch` that need no engine command support, so their tests run without it.

use std::io::Write;
use std::path::Path;

use rightkit_fs::{fold_path_text, is_network_text, links_allowed};
use serde::{Deserialize, Serialize};

use crate::ProjectError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cover {
    pub(crate) at_ms: i64,
    /// Project-relative path of the cover image.
    pub(crate) path: String,
    pub(crate) blake3: String,
}

/// A frame grabbed for a cover, not yet written to the covers folder.
pub(crate) struct Frame {
    pub(crate) at_ms: i64,
    pub(crate) ext: &'static str,
    pub(crate) bytes: Vec<u8>,
}

/// Puts an output's cover in place, unless `slot` no longer holds `seen`, the cover the frame was
/// grabbed to replace: one chosen meanwhile, by this process or another, keeps its image and its
/// record, and `None` comes back. Without a `frame` the seen cover stays. Call with the batch
/// state lock held, and save the state when a cover comes back.
pub(crate) fn put_cover(
    project: &Path,
    covers: &Path,
    key: &str,
    slot: &mut Option<Cover>,
    seen: &Option<Cover>,
    frame: Option<Frame>,
) -> Result<Option<Cover>, ProjectError> {
    if slot != seen {
        return Ok(None);
    }
    if let Some(frame) = frame {
        let path = covers.join(format!("{key}.{}", frame.ext));
        rightkit_fs::atomic_write_with(
            &path,
            rightkit_fs::AtomicOptions {
                create_parents: true,
                ..Default::default()
            },
            |file| file.write_all(&frame.bytes),
        )
        .map_err(|e| ProjectError::io(format!("writing {}", path.display()), e.into()))?;
        *slot = Some(Cover {
            at_ms: frame.at_ms,
            path: project_relative(project, &path),
            blake3: rightkit_fs::digest::blake3_bytes(&frame.bytes),
        });
    }
    Ok(slot.clone())
}

/// The path a batch state records for one of its files: relative to the project, with `/`
/// separators, when it lies inside it, however either of the two was spelled. A project on a
/// share must never record its server's name, which loading refuses.
pub(crate) fn project_relative(project: &Path, path: &Path) -> String {
    let full = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    match full(path).strip_prefix(full(project)) {
        Ok(inside) => inside
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.display().to_string(),
    }
}

/// Whether `path`, folded by [`fold_path_text`], lies in the project folder by its text.
fn in_project(project: &Path, path: &str) -> bool {
    let full = std::path::absolute(project).unwrap_or_else(|_| project.to_path_buf());
    let own = fold_path_text(&full.to_string_lossy());
    !path.split('\\').any(|part| part == "..")
        && path
            .strip_prefix(own.trim_end_matches('\\'))
            .is_some_and(|rest| rest.starts_with('\\'))
}

/// The text half of [`lut_may_be_read`]: a network path passes only inside the project.
fn lut_text_allowed(project: &Path, lut: &str) -> bool {
    let folded = fold_path_text(lut);
    !is_network_text(&folded) || in_project(project, &folded)
}

/// Whether a batch may look at the LUT a project's settings name. Settings can come from another
/// person, and on Windows looking at `\\server\share` sends that server the person's sign-in, so a
/// network path, or a link to one, passes only inside the project's own folder.
pub(crate) fn lut_may_be_read(project: &Path, lut: &str) -> bool {
    lut_text_allowed(project, lut)
        && links_allowed(Path::new(lut), &|target| {
            in_project(project, &fold_path_text(target))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lut_on_a_share_is_refused_unless_the_project_holds_it() {
        let local = tempfile::tempdir().unwrap();
        for lut in [
            "//server/share/a.cube",
            r"\\server\share\a.cube",
            r"\\?\UNC\server\share\a.cube",
            r"\??\UNC\server\share\a.cube",
        ] {
            assert!(!lut_may_be_read(local.path(), lut), "{lut}");
        }
        let cube = local.path().join("a.cube");
        assert!(lut_may_be_read(local.path(), &cube.to_string_lossy()));

        let shared = Path::new("//server/share/proj");
        assert!(lut_text_allowed(shared, "//server/share/proj/luts/a.cube"));
        for lut in [
            "//server/share/proj-2/a.cube",
            "//server/share/proj/../a.cube",
            "//other/share/proj/a.cube",
        ] {
            assert!(!lut_text_allowed(shared, lut), "{lut}");
        }
    }

    #[test]
    fn a_cover_chosen_meanwhile_keeps_its_image_and_record() {
        let d = tempfile::tempdir().unwrap();
        let covers = d.path().join("covers");
        let frame = |at_ms, bytes: &[u8]| {
            Some(Frame {
                at_ms,
                ext: "jpg",
                bytes: bytes.to_vec(),
            })
        };
        let put = |slot: &mut Option<Cover>, seen: &Option<Cover>, frame| {
            put_cover(d.path(), &covers, "main__youtube", slot, seen, frame).unwrap()
        };
        let mut slot = None;
        let chosen = put(&mut slot, &None, frame(9, b"chosen"));
        assert_eq!(slot, chosen);

        // A run that saw no cover before another process chose one.
        assert_eq!(put(&mut slot, &None, frame(2, b"automatic")), None);
        assert_eq!(slot, chosen);
        let image = covers.join("main__youtube.jpg");
        assert_eq!(std::fs::read(image).unwrap(), b"chosen");
        assert_eq!(put(&mut slot, &chosen, None), chosen);
    }

    #[test]
    fn a_render_inside_the_project_is_recorded_relative() {
        let d = tempfile::tempdir().unwrap();
        let render = d.path().join("renders").join("a.mp4");
        assert_eq!(project_relative(d.path(), &render), "renders/a.mp4");
    }

    // Only Windows takes a `..` out of the text, and only there is a path on a share.
    #[cfg(windows)]
    #[test]
    fn a_share_project_spelled_with_dot_dot_records_no_server_name() {
        let saved = project_relative(
            Path::new(r"\\server\share\old\..\proj"),
            Path::new(r"\\server\share\proj\renders\a.mp4"),
        );
        assert_eq!(saved, "renders/a.mp4");
        assert!(crate::fsutil::batch_names_stay_inside(
            "b1",
            "main__youtube",
            None,
            Some(&saved)
        ));
    }
}
