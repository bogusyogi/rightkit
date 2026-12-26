//! The library package: the files it holds, one deterministic `.tar.gz`, and the release record.
//! The same library gives the same bytes on every run. Nothing is published.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use flate2::{write::DeflateEncoder, Compression, Crc};
use rightkit_fs::digest::sha256_bytes;
use serde::Serialize;

use super::{
    build_manifest, extension, names_in, read_normalized, write_file, LibraryError, LibraryNames,
    Manifest, Release, SKIP_DIR, SKIP_EXT, SKIP_NAMES,
};

/// The package kind: the folder and file prefix of everything written.
pub const KIND: &str = "skill-library";

const BLOCK: usize = 512;
const RECORD: usize = 20 * BLOCK;

/// One file of the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub path: String,
    pub data: Vec<u8>,
}

/// A validated library ready to write.
#[derive(Debug, Clone)]
pub struct Package {
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub members: Vec<Member>,
    pub unconfirmed_rights: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseRecord {
    pub schema: u32,
    pub kind: String,
    pub name: String,
    pub version: String,
    pub visibility: String,
    pub manifest_sha256: String,
    pub skills: usize,
    pub files: usize,
    pub archive: String,
    pub archive_sha256: String,
    pub archive_size: usize,
}

impl ReleaseRecord {
    /// The record as written and printed: indented JSON in ASCII, without a final newline.
    pub fn render(&self) -> Result<String, LibraryError> {
        let text =
            serde_json::to_string_pretty(self).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut ascii = String::with_capacity(text.len());
        for c in text.chars() {
            if c < '\u{7f}' {
                ascii.push(c);
            } else {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    ascii.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
        Ok(ascii)
    }
}

/// Validate the library under `root` and read the files the package holds.
pub fn build(
    root: &Path,
    names: &LibraryNames,
    release: &Release,
) -> Result<Package, LibraryError> {
    let built = build_manifest(root, names, release)?;
    let manifest_bytes = built.manifest.render()?;
    let mut members = Vec::new();
    for rel in tree_files(root, &built.manifest)? {
        if rel == "library/manifest.json" {
            members.push(Member {
                path: rel,
                data: manifest_bytes.clone(),
            });
            continue;
        }
        let path = rel
            .split('/')
            .fold(root.to_path_buf(), |p, part| p.join(part));
        if !path.is_file() {
            continue;
        }
        let data = read_normalized(&path)?;
        members.push(Member { path: rel, data });
    }
    Ok(Package {
        manifest: built.manifest,
        manifest_bytes,
        members,
        unconfirmed_rights: built.unconfirmed_rights,
    })
}

/// The paths of the package, sorted: the manifest, the read-me, each skill's files and `_shared`.
fn tree_files(root: &Path, manifest: &Manifest) -> Result<BTreeSet<String>, LibraryError> {
    let mut out: BTreeSet<String> = ["library/manifest.json", "library/README.md"]
        .map(str::to_string)
        .into();
    for skill in &manifest.skills {
        for file in &skill.files {
            out.insert(format!("{}/{}", skill.path, file.path));
        }
    }
    let shared = root.join("library").join("_shared");
    let mut pending = vec![("library/_shared".to_string(), shared)];
    while let Some((base, dir)) = pending.pop() {
        if !dir.is_dir() {
            continue;
        }
        for name in names_in(&dir)? {
            let full = dir.join(&name);
            let rel = format!("{base}/{name}");
            if full.is_dir() {
                if name != SKIP_DIR && !super::is_link(&full) {
                    pending.push((rel, full));
                }
            } else if !SKIP_NAMES.contains(&name.as_str()) && extension(&name) != SKIP_EXT {
                out.insert(rel);
            }
        }
    }
    Ok(out)
}

/// Write the package's directory tree under `folder`.
pub fn write_tree(folder: &Path, members: &[Member]) -> Result<(), LibraryError> {
    for member in members {
        let path = member
            .path
            .split('/')
            .fold(folder.to_path_buf(), |p, part| p.join(part));
        write_file(&path, &member.data)?;
    }
    Ok(())
}

/// The archive: a POSIX (pax) tar of the members, gzipped with no name and no time.
pub fn tarball(members: &[Member]) -> Result<Vec<u8>, LibraryError> {
    gzip(&tar(members))
}

/// Every entry is a regular file of mode 0644, owned by nobody, dated zero.
fn tar(members: &[Member]) -> Vec<u8> {
    let mut out = Vec::new();
    for member in members {
        // A name the header cannot hold goes in an extended header before it.
        if !member.path.is_ascii() || member.path.len() > 100 {
            let records = pax_record("path", &member.path);
            out.extend_from_slice(&header("././@PaxHeader", 0, records.len(), b'x'));
            out.extend_from_slice(&records);
            pad(&mut out, BLOCK);
        }
        out.extend_from_slice(&header(&member.path, 0o644, member.data.len(), b'0'));
        out.extend_from_slice(&member.data);
        pad(&mut out, BLOCK);
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    pad(&mut out, RECORD);
    out
}

fn pad(out: &mut Vec<u8>, to: usize) {
    out.resize(out.len().div_ceil(to) * to, 0);
}

/// `<length> key=value\n`, where the length counts its own digits.
fn pax_record(key: &str, value: &str) -> Vec<u8> {
    let rest = key.len() + value.len() + 3;
    let mut length = rest;
    while length != rest + length.to_string().len() {
        length = rest + length.to_string().len();
    }
    format!("{length} {key}={value}\n").into_bytes()
}

/// One ustar header. A size of 8 GiB or more does not fit; a skill file is never that large.
fn header(name: &str, mode: u32, size: usize, kind: u8) -> [u8; BLOCK] {
    let mut block = [0u8; BLOCK];
    let mut put = |at: usize, bytes: &[u8]| block[at..at + bytes.len()].copy_from_slice(bytes);
    let short: Vec<u8> = name
        .chars()
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .take(100)
        .collect();
    put(0, &short);
    put(100, format!("{mode:07o}\0").as_bytes());
    put(108, b"0000000\0");
    put(116, b"0000000\0");
    put(124, format!("{size:011o}\0").as_bytes());
    put(136, b"00000000000\0");
    put(148, b"        ");
    put(156, &[kind]);
    put(257, b"ustar\x0000");
    let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
    block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    block
}

/// A gzip stream at level 9 with no file name, time zero and unknown system.
fn gzip(data: &[u8]) -> Result<Vec<u8>, LibraryError> {
    let failed = |e: std::io::Error| LibraryError::Invalid(format!("compress the archive: {e}"));
    let header = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 0xff];
    let mut encoder = DeflateEncoder::new(header, Compression::best());
    encoder.write_all(data).map_err(failed)?;
    let mut out = encoder.finish().map_err(failed)?;
    let mut crc = Crc::new();
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    Ok(out)
}

/// Write the tree, the archive and the release record under `out`, and return the record.
pub fn write(package: &Package, out: &Path) -> Result<ReleaseRecord, LibraryError> {
    let info = &package.manifest.package;
    let version = &info.version;
    write_tree(&out.join(KIND).join(version), &package.members)?;
    let archive = tarball(&package.members)?;
    let archive_name = format!("{KIND}-{version}.tar.gz");
    write_file(&out.join(&archive_name), &archive)?;
    let record = ReleaseRecord {
        schema: 1,
        kind: KIND.to_string(),
        name: info.name.clone(),
        version: version.clone(),
        visibility: info.visibility.clone(),
        manifest_sha256: sha256_bytes(&package.manifest_bytes),
        skills: package.manifest.skills.len(),
        files: package.members.len(),
        archive: archive_name,
        archive_sha256: sha256_bytes(&archive),
        archive_size: archive.len(),
    };
    let text = format!("{}\n", record.render()?);
    write_file(&out.join(format!("{KIND}-{version}.json")), text.as_bytes())?;
    Ok(record)
}
