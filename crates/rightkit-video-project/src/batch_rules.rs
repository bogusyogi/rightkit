//! Rules of `batch` that need no engine command support, so their tests run without it.

use std::path::Path;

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

#[cfg(test)]
mod tests {
    use super::*;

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
