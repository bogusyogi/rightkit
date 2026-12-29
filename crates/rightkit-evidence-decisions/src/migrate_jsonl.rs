use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use crate::{
    error::DecisionError,
    model::DecisionRecord,
    store::{value_to_record, DecisionStore, InsertDisposition},
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MigrationDiagnostic {
    pub source: String,
    pub line: usize,
    pub message: String,
    pub raw: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MigrationDisposition {
    pub source: String,
    pub line: usize,
    pub id: String,
    pub source_hash: String,
    pub disposition: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MigrationReport {
    pub inserted: Vec<MigrationDisposition>,
    pub already_present: Vec<MigrationDisposition>,
    pub malformed: Vec<MigrationDiagnostic>,
}

impl MigrationReport {
    pub fn accepted(&self) -> usize {
        self.inserted.len() + self.already_present.len()
    }
    pub fn malformed_count(&self) -> usize {
        self.malformed.len()
    }
}

pub fn migrate_jsonl(
    store: &mut DecisionStore,
    path: impl AsRef<Path>,
) -> Result<MigrationReport, DecisionError> {
    let path = path.as_ref();
    let file = File::open(path).map_err(|source| DecisionError::Io {
        path: path.display().to_string(),
        source,
    })?;
    migrate_reader(store, BufReader::new(file), path.display().to_string())
}

pub fn migrate_reader<R: BufRead>(
    store: &mut DecisionStore,
    mut reader: R,
    source: impl Into<String>,
) -> Result<MigrationReport, DecisionError> {
    let source = source.into();
    let mut report = MigrationReport::default();
    let mut buf = Vec::new();
    let mut line_number = 0usize;
    loop {
        buf.clear();
        let bytes_read = reader
            .read_until(b'\n', &mut buf)
            .map_err(|error| DecisionError::Io {
                path: source.clone(),
                source: error,
            })?;
        if bytes_read == 0 {
            break;
        }
        line_number += 1;
        if buf.ends_with(b"\n") {
            buf.pop();
            if buf.ends_with(b"\r") {
                buf.pop();
            }
        }
        let raw = match std::str::from_utf8(&buf) {
            Ok(value) => value.to_owned(),
            Err(error) => {
                report.malformed.push(MigrationDiagnostic {
                    source: source.clone(),
                    line: line_number,
                    message: error.to_string(),
                    raw: String::new(),
                });
                continue;
            }
        };
        if raw.trim().is_empty() {
            continue;
        }
        let value: Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(error) => {
                report.malformed.push(MigrationDiagnostic {
                    source: source.clone(),
                    line: line_number,
                    message: error.to_string(),
                    raw,
                });
                continue;
            }
        };
        let mut record: DecisionRecord = match value_to_record(value, Some(source.clone())) {
            Ok(record) => record,
            Err(error) => {
                report.malformed.push(MigrationDiagnostic {
                    source: source.clone(),
                    line: line_number,
                    message: error.to_string(),
                    raw,
                });
                continue;
            }
        };
        record
            .provenance
            .entry("sourceLine".into())
            .or_insert_with(|| line_number.to_string());
        let disposition = store.insert(&record)?;
        let item = MigrationDisposition {
            source: source.clone(),
            line: line_number,
            id: record.id.clone(),
            source_hash: record.source_hash.clone(),
            disposition: match disposition {
                InsertDisposition::Inserted => "inserted",
                InsertDisposition::AlreadyPresent => "already_present",
            }
            .into(),
        };
        match disposition {
            InsertDisposition::Inserted => report.inserted.push(item),
            InsertDisposition::AlreadyPresent => report.already_present.push(item),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DecisionStatus;
    use std::io::{self, Cursor, Read};

    fn sample_line(task_id: &str) -> Vec<u8> {
        let mut record = DecisionRecord::new(
            "repo-a",
            "workspace",
            task_id,
            "keep migration bounded",
            DecisionStatus::Accepted,
        );
        record.ensure_source_hash().unwrap();
        let mut bytes = serde_json::to_vec(&record).unwrap();
        bytes.push(b'\n');
        bytes
    }

    struct FailAfterFirstLine {
        first: Vec<u8>,
        offset: usize,
        error_calls: usize,
    }

    impl Read for FailAfterFirstLine {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let rem = &self.first[self.offset..];
            if !rem.is_empty() {
                let n = rem.len().min(buf.len());
                buf[..n].copy_from_slice(&rem[..n]);
                self.offset += n;
                return Ok(n);
            }
            self.error_calls += 1;
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "persistent reader failure",
            ))
        }
    }

    impl BufRead for FailAfterFirstLine {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if self.offset < self.first.len() {
                Ok(&self.first[self.offset..])
            } else {
                self.error_calls += 1;
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "persistent reader failure",
                ))
            }
        }

        fn consume(&mut self, amt: usize) {
            self.offset = (self.offset + amt).min(self.first.len());
        }
    }

    #[test]
    fn persistent_reader_io_error_returns_err_instead_of_looping() {
        let mut store = DecisionStore::in_memory().unwrap();
        let mut reader = FailAfterFirstLine {
            first: sample_line("T-io-1"),
            offset: 0,
            error_calls: 0,
        };
        let err = migrate_reader(&mut store, &mut reader, "stream.jsonl")
            .expect_err("underlying I/O error must abort migration");
        assert!(
            matches!(err, DecisionError::Io { ref path, ref source }
                if path == "stream.jsonl" && source.kind() == io::ErrorKind::BrokenPipe),
            "unexpected error: {err}"
        );
        assert_eq!(
            reader.error_calls, 1,
            "must fail immediately on first I/O error"
        );
    }

    #[test]
    fn invalid_utf8_line_records_diagnostic_and_continues_to_valid_line() {
        let mut store = DecisionStore::in_memory().unwrap();
        let mut input = Vec::new();
        input.extend_from_slice(b"\xff\xfe invalid utf8\n");
        input.extend_from_slice(&sample_line("T-utf8-2"));

        let report = migrate_reader(&mut store, Cursor::new(input), "mixed.jsonl")
            .expect("invalid UTF-8 line should be reported as malformed, not fatal I/O");
        assert_eq!(report.malformed.len(), 1);
        assert_eq!(report.malformed[0].line, 1);
        assert_eq!(report.malformed[0].source, "mixed.jsonl");
        assert_eq!(report.inserted.len(), 1);
        assert_eq!(report.inserted[0].line, 2);
    }
}
