//! What a stream stores is what was searched. A stream is read only through filters written
//! directly in its dictionary and decoded here; anything else refuses the file, naming the object.
//! A redacted copy stores each stream as the encoding of its decoded bytes and nothing more. The
//! data of an image codec is the one thing kept as it is encoded, without what is not picture.

use std::collections::HashSet;

use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::{images, unreadable, RedactError};
use crate::inspect::MAX_DECOMPRESSED_BYTES;

/// The filters that are decoded. Image codecs are not among them.
const FILTERS: [&[u8]; 5] = [
    b"FlateDecode",
    b"LZWDecode",
    b"ASCII85Decode",
    b"ASCIIHexDecode",
    b"RunLengthDecode",
];

/// The parameters of a fax codec, each a number or a boolean.
const FAX_PARAMETERS: [&[u8]; 8] = [
    b"K",
    b"EndOfLine",
    b"EncodedByteAlign",
    b"Columns",
    b"Rows",
    b"EndOfBlock",
    b"BlackIs1",
    b"DamagedRowsBeforeError",
];

fn known(name: &[u8]) -> bool {
    FILTERS.contains(&name)
}

/// An image codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Codec {
    Jpeg,
    Jpx,
    Fax,
    Jbig2,
}

impl Codec {
    fn of(filter: &[u8]) -> Option<Codec> {
        match filter {
            b"DCTDecode" => Some(Codec::Jpeg),
            b"JPXDecode" => Some(Codec::Jpx),
            b"CCITTFaxDecode" => Some(Codec::Fax),
            b"JBIG2Decode" => Some(Codec::Jbig2),
            _ => None,
        }
    }

    fn filter(self) -> &'static [u8] {
        match self {
            Codec::Jpeg => b"DCTDecode",
            Codec::Jpx => b"JPXDecode",
            Codec::Fax => b"CCITTFaxDecode",
            Codec::Jbig2 => b"JBIG2Decode",
        }
    }

    /// What a person is told the picture is.
    pub(super) fn label(self) -> &'static str {
        match self {
            Codec::Jpeg => "JPEG image",
            Codec::Jpx => "JPEG 2000 image",
            Codec::Fax => "fax image",
            Codec::Jbig2 => "JBIG2 image",
        }
    }
}

/// The codec of `stream`: the last of its filters, when that one is an image codec.
pub(super) fn codec_of(stream: &Stream) -> Option<Codec> {
    let last = match stream.dict.get(b"Filter").ok()? {
        Object::Name(name) => name.as_slice(),
        Object::Array(names) => names.last()?.as_name().ok()?,
        _ => return None,
    };
    Codec::of(last)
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

/// Most bytes an image may decode to. A colour page scanned at 600 dpi is about 100 MiB.
pub(super) const MAX_IMAGE_BYTES: usize = 256 * 1024 * 1024;

/// The bytes `stream` stands for, or `None` when that cannot be told: an external file, a filter or
/// parameter that is a reference, an unknown filter or an image codec, data that does not decode,
/// or more than [`MAX_DECOMPRESSED_BYTES`] ([`MAX_IMAGE_BYTES`] for an image).
pub(super) fn decoded(stream: &Stream) -> Option<Vec<u8>> {
    let image = stream
        .dict
        .get(b"Subtype")
        .and_then(Object::as_name)
        .is_ok_and(|name| name == b"Image");
    let limit = if image {
        MAX_IMAGE_BYTES
    } else {
        MAX_DECOMPRESSED_BYTES
    };
    decoded_within(stream, limit)
}

/// [`decoded`] with no filtered stream decoding to more than `limit`.
pub(super) fn decoded_within(stream: &Stream, limit: usize) -> Option<Vec<u8>> {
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
    stream.decompressed_content_with_limit(limit).ok()
}

/// The data of an image codec, the filters around it undone, with the codec's own parameters.
pub(super) struct Coded {
    pub(super) codec: Codec,
    pub(super) data: Vec<u8>,
    pub(super) parameters: Option<Dictionary>,
}

/// The parameters `codec` reads, or `None` when one of them is not written here.
fn codec_parameters(codec: Codec, all: &Dictionary) -> Option<Option<Dictionary>> {
    let mut kept = Dictionary::new();
    for (key, value) in all.iter() {
        let wanted = match codec {
            Codec::Jpeg => key.as_slice() == b"ColorTransform",
            Codec::Fax => FAX_PARAMETERS.contains(&key.as_slice()),
            Codec::Jbig2 => key.as_slice() == b"JBIG2Globals",
            Codec::Jpx => false,
        };
        if !wanted {
            continue;
        }
        let written = match value {
            Object::Integer(_) | Object::Boolean(_) => codec != Codec::Jbig2,
            Object::Reference(_) => codec == Codec::Jbig2,
            _ => false,
        };
        if !written {
            return None;
        }
        kept.set(key.clone(), value.clone());
    }
    Some((!kept.is_empty()).then_some(kept))
}

/// The codec data of `stream`, or `None` when it has no codec or cannot be read up to it.
pub(super) fn coded(stream: &Stream) -> Option<Coded> {
    if stream.dict.has(b"F") || stream.dict.has(b"FFilter") {
        return None;
    }
    let codec = codec_of(stream)?;
    let filters: Vec<Object> = match stream.dict.get(b"Filter").ok()? {
        Object::Array(names) => names.clone(),
        name => vec![name.clone()],
    };
    let count = filters.len();
    let parameters: Vec<Object> = match stream.dict.get(b"DecodeParms") {
        Err(_) | Ok(Object::Null) => vec![Object::Null; count],
        Ok(Object::Array(all)) if all.len() == count => all.clone(),
        Ok(Object::Dictionary(one)) if count == 1 => vec![Object::Dictionary(one.clone())],
        Ok(_) => return None,
    };
    let own = match parameters.last()? {
        Object::Null => None,
        Object::Dictionary(all) => codec_parameters(codec, all)?,
        _ => return None,
    };
    let data = if count == 1 {
        stream.content.clone()
    } else {
        let mut around = Dictionary::new();
        around.set("Filter", Object::Array(filters[..count - 1].to_vec()));
        around.set(
            "DecodeParms",
            Object::Array(parameters[..count - 1].to_vec()),
        );
        decoded(&Stream::new(around, stream.content.clone()))?
    };
    Some(Coded {
        codec,
        data,
        parameters: own,
    })
}

/// The streams that JBIG2 images take shared segments from.
fn jbig2_globals(doc: &Document) -> HashSet<ObjectId> {
    let dictionaries = doc
        .objects
        .values()
        .filter_map(|object| object.as_stream().ok())
        .filter_map(|stream| stream.dict.get(b"DecodeParms").ok());
    let mut globals = HashSet::new();
    for parameters in dictionaries {
        let all = match parameters {
            Object::Array(all) => all.iter().collect(),
            one => vec![one],
        };
        for one in all {
            let found = one
                .as_dict()
                .ok()
                .and_then(|one| one.get(b"JBIG2Globals").ok())
                .and_then(|value| value.as_reference().ok());
            globals.extend(found);
        }
    }
    globals
}

/// Only a picture may be stored in an image codec.
fn is_picture(doc: &Document, dict: &Dictionary) -> bool {
    match dict.get(b"Subtype") {
        Ok(subtype) => crate::inspect::deref_obj(doc, subtype)
            .is_some_and(|o| o.as_name().is_ok_and(|name| name == b"Image")),
        Err(_) => dict.has(b"Width") && dict.has(b"Height"),
    }
}

/// `stream` as a redacted copy stores it, or `None` when it cannot be told what it holds.
fn stored_form(
    doc: &Document,
    id: ObjectId,
    stream: &Stream,
    globals: &HashSet<ObjectId>,
) -> Option<Stream> {
    let mut out = stream.clone();
    if codec_of(stream).is_some() {
        if !is_picture(doc, &stream.dict) {
            return None;
        }
        let coded = coded(stream)?;
        let data = images::picture_only(coded.codec, &coded.data)?;
        out.dict
            .set("Filter", Object::Name(coded.codec.filter().to_vec()));
        match coded.parameters {
            Some(parameters) => out.dict.set("DecodeParms", parameters),
            None => {
                out.dict.remove(b"DecodeParms");
            }
        }
        out.set_content(data);
    } else {
        let mut plain = decoded(stream)?;
        if globals.contains(&id) {
            plain = images::jbig2_without_extensions(&plain)?;
        }
        out.set_plain_content(plain);
        out.compress().ok()?;
    }
    Some(out)
}

/// The streams of `doc`, by id.
fn streams(doc: &Document) -> Vec<ObjectId> {
    doc.objects
        .iter()
        .filter(|(_, object)| object.as_stream().is_ok())
        .map(|(id, _)| *id)
        .collect()
}

/// Writes every stream of `doc` again from what it decodes to.
pub(super) fn canonicalize(doc: &mut Document) -> Result<(), RedactError> {
    let globals = jbig2_globals(doc);
    for id in streams(doc) {
        let form = doc
            .get_object(id)
            .ok()
            .and_then(|object| object.as_stream().ok())
            .and_then(|stream| stored_form(doc, id, stream, &globals))
            .ok_or_else(|| unreadable(id))?;
        doc.set_object(id, form);
    }
    Ok(())
}

/// True when `stream` is exactly the entries its `/W` and `/Index` or `/Size` say, with no byte
/// more.
fn is_entries(stream: &Stream) -> bool {
    let numbers = |key: &[u8]| -> Option<Vec<usize>> {
        let all = stream.dict.get(key).ok()?.as_array().ok()?;
        all.iter()
            .map(|n| usize::try_from(n.as_i64().ok()?).ok())
            .collect()
    };
    let width = numbers(b"W")
        .filter(|widths| widths.len() == 3)
        .and_then(|widths| widths.into_iter().try_fold(0usize, usize::checked_add));
    let size = stream.dict.get(b"Size").and_then(Object::as_i64).ok();
    let count = numbers(b"Index")
        .and_then(|index| {
            let mut counts = index.into_iter().skip(1).step_by(2);
            counts.try_fold(0usize, usize::checked_add)
        })
        .or_else(|| usize::try_from(size?).ok());
    let length = count.and_then(|count| count.checked_mul(width?));
    decoded(stream).is_some_and(|data| Some(data.len()) == length)
}

/// The file's own cross-reference stream: the object at the place `startxref` names, whose trailer
/// was read, that nothing refers to and that is exactly its entries. The loader keeps it among the
/// objects and every save writes it anew. No other stream that calls itself one is this.
pub(super) fn own_index(doc: &Document) -> Option<ObjectId> {
    let index = doc
        .reference_table
        .entries
        .iter()
        .find_map(|(&number, entry)| {
            let XrefEntry::Normal { offset, generation } = *entry else {
                return None;
            };
            (usize::try_from(offset).ok() == Some(doc.xref_start)).then_some((number, generation))
        })?;
    let stream = doc.get_object(index).ok()?.as_stream().ok()?;
    if !stream.dict.has_type(b"XRef") || !is_entries(stream) {
        return None;
    }
    fn names(object: &Object, id: ObjectId) -> bool {
        match object {
            Object::Reference(found) => *found == id,
            Object::Array(items) => items.iter().any(|item| names(item, id)),
            Object::Dictionary(dict) => dict.iter().any(|(_, value)| names(value, id)),
            Object::Stream(stream) => stream.dict.iter().any(|(_, value)| names(value, id)),
            _ => false,
        }
    }
    let referred = doc.objects.values().any(|object| names(object, index))
        || doc.trailer.iter().any(|(_, value)| names(value, index));
    (!referred).then_some(index)
}

/// Refuses a file with a stream that holds a byte the search does not read.
pub(super) fn check(doc: &Document) -> Result<(), RedactError> {
    let globals = jbig2_globals(doc);
    let index = own_index(doc);
    for id in streams(doc) {
        let Some(stream) = doc.get_object(id).ok().and_then(|o| o.as_stream().ok()) else {
            continue;
        };
        // With no filter the file's own index holds nothing but what the search reads.
        if index == Some(id) && !stream.dict.has(b"Filter") {
            continue;
        }
        let form = stored_form(doc, id, stream, &globals).ok_or_else(|| unreadable(id))?;
        let same = |key: &[u8]| form.dict.get(key).ok() == stream.dict.get(key).ok();
        if form.content != stream.content || !same(b"Filter") || !same(b"DecodeParms") {
            return Err(unreadable(id));
        }
    }
    Ok(())
}
