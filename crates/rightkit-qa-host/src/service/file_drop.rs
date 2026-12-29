//! What the owner's `drop_file` order may hand to the page.

use serde_json::Value;
use std::path::PathBuf;

pub const MAX_DROP_BYTES: u64 = 16 * 1024 * 1024;

/// The `path` of a `drop_file` order: an absolute path to a regular file of at most
/// [`MAX_DROP_BYTES`], never a folder or a link.
pub fn dropped_file(params: &Value) -> Result<PathBuf, String> {
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("'path' must be an absolute file path")?;
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|e| format!("cannot read the file to drop: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("drop_file refuses a link".into());
    }
    if !meta.is_file() {
        return Err("drop_file takes a regular file, not a folder".into());
    }
    if meta.len() > MAX_DROP_BYTES {
        return Err(format!("drop_file takes at most {MAX_DROP_BYTES} bytes"));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_small_regular_file_named_absolutely_is_dropped() {
        let dir = std::env::temp_dir().join(format!("rk-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        std::fs::write(&file, b"png").unwrap();
        let big = dir.join("big.bin");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_DROP_BYTES + 1)
            .unwrap();
        let order = |p: &std::path::Path| dropped_file(&json!({"path": p}));

        assert_eq!(order(&file), Ok(file.clone()));
        assert!(order(&dir).unwrap_err().contains("folder"));
        assert!(order(&big).unwrap_err().contains("at most"));
        assert!(order(std::path::Path::new("a.png"))
            .unwrap_err()
            .contains("absolute"));
        #[cfg(unix)]
        {
            let link = dir.join("link.png");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(order(&link).unwrap_err().contains("link"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
