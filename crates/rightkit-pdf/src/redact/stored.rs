//! What a stream stores is what was searched. A stream is read only through filters written
//! directly in its dictionary and decoded here; anything else refuses the file, naming the object.
//! A redacted copy stores each stream as the encoding of its decoded bytes and nothing more.

use lopdf::{Document, Object, Stream};

use super::{unreadable, RedactError};
use crate::inspect::MAX_DECOMPRESSED_BYTES;

/// The filters that are decoded. Image codecs are not among them.
const FILTERS: [&[u8]; 5] = [
    b"FlateDecode",
    b"LZWDecode",
    b"ASCII85Decode",
    b"ASCIIHexDecode",
    b"RunLengthDecode",
];

fn known(name: &[u8]) -> bool {
    FILTERS.contains(&name)
}

/// True when the parameters are written here, with a predictor that is undone.
fn direct(params: &Object) -> bool {
    match params {
        Object::Null => true,
        Object::Dictionary(dict) => dict.iter().all(|(key, value)| {
            !matches!(value, Object::Reference(_))
                && (key.as_slice() != b"Predictor"
                    || value.as_i64().is_ok_and(|p| matches!(p, 1 | 2 | 10..=15)))
        }),
        _ => false,
    }
}

/// The bytes `stream` stands for, or `None` when that cannot be told: an external file, a filter or
/// parameter that is a reference, an unknown filter, data that does not decode.
pub(super) fn decoded(stream: &Stream) -> Option<Vec<u8>> {
    if stream.dict.has(b"F") || stream.dict.has(b"FFilter") {
        return None;
    }
    let filters = match stream.dict.get(b"Filter") {
        Err(_) | Ok(Object::Null) => 0,
        Ok(Object::Name(name)) if known(name) => 1,
        Ok(Object::Array(names)) if names.iter().all(|n| n.as_name().is_ok_and(known)) => {
            names.len()
        }
        Ok(_) => return None,
    };
    if filters == 0 {
        return Some(stream.content.clone());
    }
    let parameters = match stream.dict.get(b"DecodeParms") {
        Err(_) => true,
        Ok(Object::Array(all)) => all.iter().all(direct),
        Ok(one) => direct(one),
    };
    if !parameters {
        return None;
    }
    stream
        .decompressed_content_with_limit(MAX_DECOMPRESSED_BYTES)
        .ok()
}

/// `stream` holding `plain` and no other byte.
fn store(stream: &mut Stream, plain: Vec<u8>) -> Result<(), RedactError> {
    stream.set_plain_content(plain);
    stream
        .compress()
        .map_err(|e| RedactError::Write(e.to_string()))
}

/// Writes every stream of `doc` again from what it decodes to.
pub(super) fn canonicalize(doc: &mut Document) -> Result<(), RedactError> {
    for (id, object) in doc.objects.iter_mut() {
        let Object::Stream(stream) = object else {
            continue;
        };
        let plain = decoded(stream).ok_or_else(|| unreadable(*id))?;
        store(stream, plain)?;
    }
    Ok(())
}

/// Refuses a file with a stream that holds a byte the search does not read.
pub(super) fn check(doc: &Document) -> Result<(), RedactError> {
    for (id, object) in &doc.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        let plain = decoded(stream).ok_or_else(|| unreadable(*id))?;
        let mut again = stream.clone();
        store(&mut again, plain)?;
        if again.content != stream.content
            || again.dict.get(b"Filter").ok() != stream.dict.get(b"Filter").ok()
        {
            return Err(unreadable(*id));
        }
    }
    Ok(())
}
