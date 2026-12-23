//! Whether a path names another computer, by its text alone.

/// True for `\\server\share` in any mix of slashes, for its long form `\\?\UNC\server\share` and for the
/// device forms `\\.\` and `\??\`. Windows contacts the server as soon as such a path is looked at, so
/// a caller asks this before the first look at a path it was handed. A device form of a drive
/// (`\\?\C:\`) or of a `Volume{...}` name is a local path.
/// Reads nothing from the disk and answers the same on every system.
pub fn names_other_computer(path: &str) -> bool {
    let text = path.trim().replace('/', "\\");
    let device = [r"\\?\", r"\\.\", r"\??\"];
    if let Some(rest) = device.iter().find_map(|form| text.strip_prefix(form)) {
        let mut chars = rest.chars();
        let drive =
            chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':');
        let volume = rest
            .get(..7)
            .is_some_and(|name| name.eq_ignore_ascii_case("volume{"));
        return !drive && !volume;
    }
    text.starts_with(r"\\")
}

#[cfg(test)]
mod tests {
    use super::names_other_computer;

    #[test]
    fn a_path_to_another_computer_is_told_by_its_text() {
        for path in [
            r"\\server\share\a.txt",
            "//server/share/a.txt",
            r"\/server/share",
            r"/\server\share",
            r"  \\server\share",
            r"\\?\UNC\server\share",
            r"//?/unc/server/share",
            r"\\.\UNC\server\share",
            r"\??\UNC\server\share",
            r"\\?\GLOBALROOT\Device\Mup\server\share",
        ] {
            assert!(names_other_computer(path), "{path}");
        }
        for path in [
            r"C:\work\a.txt",
            r"\\?\C:\work\a.txt",
            r"\\.\C:\work",
            r"\??\C:\work",
            r"\\?\Volume{0a1b}\work",
            "/home/ann/work",
            "work/a.txt",
            r"work\a.txt",
            r"\work\a.txt",
            "",
        ] {
            assert!(!names_other_computer(path), "{path}");
        }
    }
}
