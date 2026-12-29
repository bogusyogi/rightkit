use super::*;

pub(crate) fn plugin_source_sha256(source_path: &FsPath) -> Result<String, String> {
    let source = source_path
        .canonicalize()
        .map_err(|e| format!("failed to canonicalize plugin source: {e}"))?;
    if !source.is_dir() {
        return Err("plugin source is not a directory".to_string());
    }
    let mut files = Vec::new();
    collect_plugin_source_files(&source, &mut files)?;
    files.sort();

    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    for file in files {
        let relative = file
            .strip_prefix(&source)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(relative.as_bytes());
        hasher.update(&[0]);
        let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update(&[0xff]);
    }
    Ok(hasher.finalize())
}

pub(super) fn collect_plugin_source_files(
    dir: &FsPath,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_dir() {
            collect_plugin_source_files(&path, files)?;
        } else if file_type.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

/// Largest compressed plugin package accepted.
pub(crate) const MAX_PLUGIN_PACKAGE_BYTES: usize = 64 * 1024 * 1024;
/// Most entries one plugin package may hold.
const MAX_PLUGIN_ARCHIVE_ENTRIES: usize = 4096;
/// Largest single file in a plugin package.
const MAX_PLUGIN_SINGLE_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Largest total of all files in a plugin package.
const MAX_PLUGIN_EXPANDED_BYTES: u64 = 64 * 1024 * 1024;
/// Most bytes ever decompressed: the files plus each entry's headers and padding.
const MAX_PLUGIN_STREAM_BYTES: u64 =
    MAX_PLUGIN_EXPANDED_BYTES + MAX_PLUGIN_ARCHIVE_ENTRIES as u64 * 2048;

/// Unpack a `.tar.gz` plugin package into `destination`, a scratch directory that is removed
/// when the package is refused. Only regular files and directories within the limits above are
/// written.
pub(crate) fn unpack_plugin_package(bytes: &[u8], destination: &FsPath) -> Result<PathBuf, String> {
    std::fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    let unpacked = unpack_plugin_entries(bytes, destination)
        .and_then(|()| find_packaged_plugin_root(destination));
    if unpacked.is_err() {
        let _ = std::fs::remove_dir_all(destination);
    }
    unpacked
}

fn unpack_plugin_entries(bytes: &[u8], destination: &FsPath) -> Result<(), String> {
    let over_stream = || "plugin package expands past the size limit".to_string();
    let decoder = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
    // One byte past the limit, so a spent reader means the package is over it.
    let bounded = std::io::Read::take(decoder, MAX_PLUGIN_STREAM_BYTES + 1);
    let mut archive = tar::Archive::new(bounded);
    let mut expanded = 0u64;
    for (index, entry) in archive.entries().map_err(|e| e.to_string())?.enumerate() {
        let mut entry = entry.map_err(|e| e.to_string())?;
        if index >= MAX_PLUGIN_ARCHIVE_ENTRIES {
            return Err("plugin package holds too many entries".into());
        }
        let kind = entry.header().entry_type();
        if !matches!(kind, tar::EntryType::Regular | tar::EntryType::Directory) {
            return Err("plugin package holds an entry that is not a file or directory".into());
        }
        // Judged from the declared size, before anything of the entry is written.
        let size = entry.size();
        if size > MAX_PLUGIN_SINGLE_FILE_BYTES {
            return Err("plugin package holds a file over the size limit".into());
        }
        expanded = expanded.saturating_add(size);
        if expanded > MAX_PLUGIN_EXPANDED_BYTES {
            return Err(over_stream());
        }
        if !entry.unpack_in(destination).map_err(|e| e.to_string())? {
            return Err("plugin package entry leaves the package directory".into());
        }
    }
    if archive.into_inner().limit() == 0 {
        return Err(over_stream());
    }
    Ok(())
}

pub(super) fn find_packaged_plugin_root(destination: &FsPath) -> Result<PathBuf, String> {
    if destination.join("plugin.json").exists() {
        return Ok(destination.to_path_buf());
    }
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(destination).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.is_dir() && path.join("plugin.json").exists() {
            candidates.push(path);
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        0 => Err("plugin package did not contain plugin.json".into()),
        _ => Err("plugin package contained multiple plugin roots".into()),
    }
}

#[cfg(test)]
mod package_tests {
    use super::*;
    use std::io::Read;

    type Builder = tar::Builder<flate2::write::GzEncoder<Vec<u8>>>;

    fn package(fill: impl FnOnce(&mut Builder)) -> Vec<u8> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(gzip);
        add_file(&mut builder, "plugin.json", 2);
        fill(&mut builder);
        builder.into_inner().expect("tar").finish().expect("gzip")
    }

    fn add_file(builder: &mut Builder, name: &str, size: u64) {
        let mut header = tar::Header::new_gnu();
        header.set_size(size);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, name, std::io::repeat(b' ').take(size))
            .expect("append");
    }

    fn refused(bytes: &[u8], why: &str) {
        let scratch = tempfile::tempdir().expect("scratch");
        let destination = scratch.path().join("unpacked");
        let error = unpack_plugin_package(bytes, &destination).expect_err("refused");
        assert!(error.contains(why), "{error}");
        assert!(!destination.exists(), "a refused package leaves nothing");
    }

    // rk-test: contract
    #[test]
    fn a_plain_package_unpacks() {
        let scratch = tempfile::tempdir().expect("scratch");
        let bytes = package(|b| add_file(b, "lib/main.js", 10));
        let root = unpack_plugin_package(&bytes, scratch.path()).expect("unpacked");
        assert_eq!(
            std::fs::metadata(root.join("lib/main.js"))
                .expect("file")
                .len(),
            10
        );
    }

    // rk-test: contract
    #[test]
    fn a_local_file_is_read_no_further_than_the_limit() {
        use super::super::marketplace::read_file_bounded;
        let scratch = tempfile::tempdir().expect("scratch");
        let path = scratch.path().join("package");
        std::fs::write(&path, [0u8; 9]).expect("write");
        assert_eq!(
            read_file_bounded(&path, 9, "package").expect("read").len(),
            9
        );
        let error = read_file_bounded(&path, 8, "package").expect_err("refused");
        assert!(error.contains("over the size limit"), "{error}");
    }

    // rk-test: contract
    #[test]
    fn a_link_entry_is_refused() {
        for kind in [tar::EntryType::Symlink, tar::EntryType::Link] {
            let bytes = package(|b| {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(kind);
                header.set_size(0);
                b.append_link(&mut header, "link", "plugin.json")
                    .expect("link");
            });
            refused(&bytes, "not a file or directory");
        }
    }

    // rk-test: contract
    #[test]
    fn too_many_entries_are_refused() {
        let bytes = package(|b| {
            for i in 0..MAX_PLUGIN_ARCHIVE_ENTRIES {
                add_file(b, &format!("f{i}"), 0);
            }
        });
        refused(&bytes, "too many entries");
    }

    // rk-test: contract
    #[test]
    fn a_small_package_that_expands_past_the_limits_is_refused() {
        let one = package(|b| add_file(b, "big", MAX_PLUGIN_SINGLE_FILE_BYTES + 1));
        assert!(one.len() < 1024 * 1024, "the input stays small");
        refused(&one, "file over the size limit");
        let many = package(|b| {
            for name in ["a", "b", "c"] {
                add_file(b, name, MAX_PLUGIN_EXPANDED_BYTES / 3 + 1);
            }
        });
        refused(&many, "expands past the size limit");
    }
}
