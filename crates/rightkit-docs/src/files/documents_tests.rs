// Concurrency test for documents.rs atomic save path.
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("rightkit-docs-files-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn concurrent_same_target_writes_are_serialized_and_complete() {
    let path = fixture("concurrent-docx-save.docx");
    std::fs::write(&path, b"initial").unwrap();
    let path = path.to_str().unwrap().to_string();
    let values: Vec<Vec<u8>> = (0..8)
        .map(|index| format!("complete-write-{index:02}").into_bytes())
        .collect();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(values.len()));
    let handles = values
        .iter()
        .cloned()
        .map(|value| {
            let path = path.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                super::write_raw_bytes(&path, &value).unwrap();
            })
        })
        .collect::<Vec<_>>();
    for handle in handles {
        handle.join().unwrap();
    }
    let result = std::fs::read(&path).unwrap();
    assert!(
        values.iter().any(|value| value == &result),
        "partial or unknown final bytes"
    );
    let temp_prefix = ".concurrent-docx-save.docx.rktmp-";
    let backup_prefix = ".concurrent-docx-save.docx.vr-bak-";
    assert!(
        !std::fs::read_dir(std::path::Path::new(&path).parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .any(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.starts_with(temp_prefix) || name.starts_with(backup_prefix)
            })
    );
}

/// The digest matches when the save starts and the file changes while the new bytes are written:
/// only the comparison immediately before the replace can see it.
#[test]
fn a_change_while_the_new_bytes_are_written_is_a_conflict() {
    let path = fixture("changed-between-checks.docx");
    std::fs::write(&path, b"opened").unwrap();
    let opened = rightkit_fs::digest::sha256_bytes(b"opened");
    let result = super::write_atomic(
        path.to_str().unwrap(),
        Some(&opened),
        super::MAX_BINARY_BYTES,
        |candidate| {
            std::fs::write(&path, b"changed outside")?;
            std::io::Write::write_all(candidate, b"mine")
        },
    );
    assert_eq!(result, Err(super::WRITE_CONFLICT.to_string()));
    assert_eq!(std::fs::read(&path).unwrap(), b"changed outside");
}

/// One sparse file over the text limit, with its true digest: only the limit of the save differs.
#[test]
fn a_file_over_the_text_limit_is_refused_by_a_checked_text_save_but_not_a_binary_one() {
    let path = fixture("over-text-limit.txt");
    let length = super::MAX_TEXT_BYTES + 1;
    std::fs::File::create(&path)
        .unwrap()
        .set_len(length)
        .unwrap();
    let opened = rightkit_fs::digest::sha256_bytes(&vec![0; length as usize]);
    let name = path.to_str().unwrap();

    let text = super::write(name, "mine", "UTF-8", Some(&opened));
    assert_eq!(text.err(), Some(super::WRITE_CONFLICT.to_string()));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), length);

    super::write_raw_bytes_checked(name, b"mine", Some(&opened)).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"mine");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_pdf_larger_than_the_binary_limit_saves_over_its_own_source() {
    let length = super::MAX_IMAGE_BYTES + 1;
    let path = std::env::temp_dir().join(format!("rightkit-docs-large-{}.pdf", std::process::id()));
    std::fs::File::create(&path)
        .unwrap()
        .set_len(length)
        .unwrap();
    let opened = rightkit_fs::digest::sha256_bytes(&vec![0; length as usize]);
    let name = path.to_str().unwrap();
    let larger = vec![1; super::MAX_BINARY_BYTES as usize + 1];

    super::write_pdf_bytes(name, &larger, Some(&opened)).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), larger.len() as u64);
    // The file is no longer the one that was opened.
    let stale = super::write_pdf_bytes(name, b"mine", Some(&opened));
    assert_eq!(stale.err(), Some(super::WRITE_CONFLICT.to_string()));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_save_of_bytes_alone_holds_the_pdf_limit_for_a_pdf_only() {
    let larger = vec![1; super::MAX_BINARY_BYTES as usize + 1];
    let pdf = fixture("bytes-alone.PDF");
    super::write_raw_bytes_checked(pdf.to_str().unwrap(), &larger, None).unwrap();
    assert_eq!(std::fs::metadata(&pdf).unwrap().len(), larger.len() as u64);
    std::fs::remove_file(&pdf).unwrap();

    let other = fixture("bytes-alone.docx");
    std::fs::write(&other, b"kept").unwrap();
    assert!(super::write_raw_bytes_checked(other.to_str().unwrap(), &larger, None).is_err());
    assert_eq!(std::fs::read(&other).unwrap(), b"kept");
    std::fs::remove_file(&other).unwrap();
}

/// A file that never ends. It fails once far past the limit under test, so an unbounded read
/// ends the test instead of hanging it.
struct Endless {
    served: u64,
}

impl std::io::Read for Endless {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.served > 1024 * 1024 {
            return Err(std::io::Error::other("read far past the limit"));
        }
        buffer.fill(0);
        self.served += buffer.len() as u64;
        Ok(buffer.len())
    }
}

#[test]
fn the_digest_read_stops_one_byte_past_the_limit() {
    let mut endless = Endless { served: 0 };
    let result = super::bounded_sha256(&mut endless, 1000);
    assert_eq!(
        result,
        Err("document is too large to save safely".to_string())
    );
    assert_eq!(endless.served, 1001);
}

/// Every row of the shared classification table must classify to its expected format through
/// `format_of`, the same rows the TypeScript layer and the e2e journey read.
#[test]
fn format_classification_matches_shared_cases() {
    let rows = include_str!("../../data/document_format_cases.tsv");
    let mut checked = 0usize;
    for line in rows.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, expected) = line
            .split_once('\t')
            .unwrap_or_else(|| panic!("case row needs path<TAB>format: {line:?}"));
        let path = format!("/docs/cls/{name}");
        assert_eq!(
            super::format_of(&path),
            expected,
            "format_of disagrees with data/document_format_cases.tsv for {name:?}"
        );
        checked += 1;
    }
    assert!(checked > 0, "shared classification table has no rows");
}

#[test]
fn a_text_read_stops_at_its_limit_even_when_the_file_grew_after_the_size_check() {
    let bytes = vec![b'a'; super::MAX_TEXT_BYTES as usize + 1];
    assert!(super::read_capped(&bytes[..], super::MAX_TEXT_BYTES).is_err());
    assert_eq!(super::read_capped(&bytes[..10], 10).unwrap().len(), 10);
}
