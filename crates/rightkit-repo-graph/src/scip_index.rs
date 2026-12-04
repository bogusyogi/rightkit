//! A minimal reader for the SCIP index protobuf (Blueprint work order 07.1).
//!
//! No protobuf crate is available in the workspace for this crate, so this reads the wire format
//! directly and keeps only what rank 5 needs: each document's relative path and language, its
//! text when the indexer embedded it, and every occurrence's range, symbol and role bits. The
//! existing `providers::scip` module reads the portable JSON transport; this reads the binary
//! `index.scip` an indexer writes. Unknown fields are skipped, so a newer index still reads.
//!
//! Field numbers follow `scip.proto`: `Index.metadata = 1`, `Index.documents = 2`;
//! `Metadata.tool_info = 2`, `Metadata.project_root = 3`; `ToolInfo.name = 1`, `version = 2`;
//! `Document.relative_path = 1`, `occurrences = 2`, `language = 4`, `text = 5`;
//! `Occurrence.range = 1` (packed), `symbol = 2`, `symbol_roles = 3`.

/// Largest index the reader accepts.
pub const MAX_INDEX_BYTES: usize = 512 * 1024 * 1024;

/// Most documents one index may hold.
pub const MAX_DOCUMENTS: usize = 200_000;

/// Most occurrences one document may hold.
pub const MAX_OCCURRENCES_PER_DOCUMENT: usize = 2_000_000;

/// The `symbol_roles` bit of a definition.
pub const ROLE_DEFINITION: u32 = 1;

/// Why an index could not be read. Small and `Copy` so it travels in a `Result` cheaply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScipReadError {
    /// The bytes end inside a field.
    Truncated,
    /// A field uses a wire type the format does not define for it.
    BadWireType,
    /// A string field is not UTF-8.
    BadUtf8,
    /// A varint runs past ten bytes.
    BadVarint,
    /// The index is larger than [`MAX_INDEX_BYTES`].
    TooLarge,
    /// A count cap was exceeded.
    TooMany,
}

/// A source range, zero-based, end exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

impl Span {
    /// A SCIP range is three numbers (line, start, end) or four (start line, start, end line,
    /// end). Anything else, or a negative number, is no range.
    pub fn from_numbers(numbers: &[i32]) -> Option<Self> {
        let value = |index: usize| u32::try_from(*numbers.get(index)?).ok();
        match numbers.len() {
            3 => Some(Self {
                start_line: value(0)?,
                start_col: value(1)?,
                end_line: value(0)?,
                end_col: value(2)?,
            }),
            4 => Some(Self {
                start_line: value(0)?,
                start_col: value(1)?,
                end_line: value(2)?,
                end_col: value(3)?,
            }),
            _ => None,
        }
    }
}

/// One occurrence of a symbol in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScipOccurrence {
    pub span: Span,
    pub symbol: String,
    pub roles: u32,
}

impl ScipOccurrence {
    pub fn is_definition(&self) -> bool {
        self.roles & ROLE_DEFINITION != 0
    }

    /// A `local N` symbol is private to its document and never a cross-file target.
    pub fn is_local(&self) -> bool {
        self.symbol.starts_with("local ")
    }
}

/// One indexed document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScipDocument {
    pub path: String,
    pub language: String,
    /// The document's text when the indexer embedded it.
    pub text: Option<String>,
    pub occurrences: Vec<ScipOccurrence>,
}

/// A parsed index.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScipIndex {
    pub tool_name: String,
    pub tool_version: String,
    pub project_root: String,
    pub documents: Vec<ScipDocument>,
}

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Skipped,
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn varint(&mut self) -> Result<u64, ScipReadError> {
        let mut result = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = *self.bytes.get(self.pos).ok_or(ScipReadError::Truncated)?;
            self.pos += 1;
            if shift >= 64 {
                return Err(ScipReadError::BadVarint);
            }
            result |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], ScipReadError> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or(ScipReadError::Truncated)?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(ScipReadError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn field(&mut self) -> Result<Option<(u32, Field<'a>)>, ScipReadError> {
        if self.done() {
            return Ok(None);
        }
        let key = self.varint()?;
        let number = u32::try_from(key >> 3).map_err(|_| ScipReadError::BadWireType)?;
        let value = match key & 7 {
            0 => Field::Varint(self.varint()?),
            1 => {
                self.take(8)?;
                Field::Skipped
            }
            2 => {
                let length =
                    usize::try_from(self.varint()?).map_err(|_| ScipReadError::Truncated)?;
                Field::Bytes(self.take(length)?)
            }
            5 => {
                self.take(4)?;
                Field::Skipped
            }
            _ => return Err(ScipReadError::BadWireType),
        };
        Ok(Some((number, value)))
    }
}

fn text(bytes: &[u8]) -> Result<String, ScipReadError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| ScipReadError::BadUtf8)
}

fn push_packed(bytes: &[u8], out: &mut Vec<i32>) -> Result<(), ScipReadError> {
    let mut reader = Reader::new(bytes);
    while !reader.done() {
        out.push(reader.varint()? as i32);
    }
    Ok(())
}

fn read_occurrence(bytes: &[u8]) -> Result<Option<ScipOccurrence>, ScipReadError> {
    let mut reader = Reader::new(bytes);
    let mut numbers: Vec<i32> = Vec::new();
    let mut symbol = String::new();
    let mut roles = 0u32;
    while let Some((number, value)) = reader.field()? {
        match (number, value) {
            (1, Field::Bytes(packed)) => push_packed(packed, &mut numbers)?,
            (1, Field::Varint(single)) => numbers.push(single as i32),
            (2, Field::Bytes(raw)) => symbol = text(raw)?,
            (3, Field::Varint(bits)) => roles = bits as u32,
            _ => {}
        }
    }
    Ok(Span::from_numbers(&numbers).map(|span| ScipOccurrence {
        span,
        symbol,
        roles,
    }))
}

fn read_document(bytes: &[u8]) -> Result<ScipDocument, ScipReadError> {
    let mut reader = Reader::new(bytes);
    let mut document = ScipDocument::default();
    while let Some((number, value)) = reader.field()? {
        match (number, value) {
            (1, Field::Bytes(raw)) => document.path = text(raw)?,
            (2, Field::Bytes(raw)) => {
                if document.occurrences.len() >= MAX_OCCURRENCES_PER_DOCUMENT {
                    return Err(ScipReadError::TooMany);
                }
                if let Some(occurrence) = read_occurrence(raw)? {
                    document.occurrences.push(occurrence);
                }
            }
            (4, Field::Bytes(raw)) => document.language = text(raw)?,
            (5, Field::Bytes(raw)) => document.text = Some(text(raw)?),
            _ => {}
        }
    }
    Ok(document)
}

fn read_tool(bytes: &[u8], index: &mut ScipIndex) -> Result<(), ScipReadError> {
    let mut reader = Reader::new(bytes);
    while let Some((number, value)) = reader.field()? {
        match (number, value) {
            (1, Field::Bytes(raw)) => index.tool_name = text(raw)?,
            (2, Field::Bytes(raw)) => index.tool_version = text(raw)?,
            _ => {}
        }
    }
    Ok(())
}

fn read_metadata(bytes: &[u8], index: &mut ScipIndex) -> Result<(), ScipReadError> {
    let mut reader = Reader::new(bytes);
    while let Some((number, value)) = reader.field()? {
        match (number, value) {
            (2, Field::Bytes(raw)) => read_tool(raw, index)?,
            (3, Field::Bytes(raw)) => index.project_root = text(raw)?,
            _ => {}
        }
    }
    Ok(())
}

/// Read a binary SCIP index. A document with no path is kept out, and an occurrence with no valid
/// range is dropped, so a damaged record never becomes an edge.
pub fn read_index(bytes: &[u8]) -> Result<ScipIndex, ScipReadError> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(ScipReadError::TooLarge);
    }
    let mut reader = Reader::new(bytes);
    let mut index = ScipIndex::default();
    while let Some((number, value)) = reader.field()? {
        match (number, value) {
            (1, Field::Bytes(raw)) => read_metadata(raw, &mut index)?,
            (2, Field::Bytes(raw)) => {
                if index.documents.len() >= MAX_DOCUMENTS {
                    return Err(ScipReadError::TooMany);
                }
                let document = read_document(raw)?;
                if !document.path.is_empty() {
                    index.documents.push(document);
                }
            }
            _ => {}
        }
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    fn bytes_field(number: u32, payload: &[u8], out: &mut Vec<u8>) {
        varint((u64::from(number) << 3) | 2, out);
        varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    fn occurrence(range: &[u64], symbol: &str, roles: u64) -> Vec<u8> {
        let mut packed = Vec::new();
        for number in range {
            varint(*number, &mut packed);
        }
        let mut out = Vec::new();
        bytes_field(1, &packed, &mut out);
        bytes_field(2, symbol.as_bytes(), &mut out);
        varint(3 << 3, &mut out);
        varint(roles, &mut out);
        out
    }

    #[test]
    fn reads_documents_and_occurrences() {
        let mut document = Vec::new();
        bytes_field(1, b"src/a.py", &mut document);
        bytes_field(2, &occurrence(&[3, 4, 9], "py a#f().", 1), &mut document);
        bytes_field(2, &occurrence(&[7, 2, 7, 8], "py a#f().", 0), &mut document);
        let mut index = Vec::new();
        bytes_field(2, &document, &mut index);
        let parsed = read_index(&index).expect("index reads");
        assert_eq!(parsed.documents.len(), 1);
        let occurrences = &parsed.documents[0].occurrences;
        assert_eq!(occurrences.len(), 2);
        assert!(occurrences[0].is_definition());
        assert_eq!(occurrences[1].span.start_line, 7);
        assert!(!occurrences[1].is_definition());
    }

    #[test]
    fn a_truncated_index_is_an_error() {
        let mut index = Vec::new();
        bytes_field(2, b"abcdef", &mut index);
        index.truncate(index.len() - 2);
        assert_eq!(read_index(&index), Err(ScipReadError::Truncated));
    }
}
