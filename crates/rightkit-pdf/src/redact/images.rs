//! Pictures. Pixels outside every mark are shown content.
//!
//! - An image whose every drawn place is clear of every mark keeps its compressed data, without
//!   what is not picture: metadata, thumbnails, comments and bytes after the end.
//! - A JPEG (gray or RGB, 8 bit) under a mark is decoded, the pixels under the mark are
//!   overwritten, in its soft mask and mask too, and it is stored losslessly. The marked place
//!   gets its own copy, so another place that draws the same image keeps it as it was.
//! - A CMYK JPEG, JPEG 2000, fax or JBIG2 image under a mark refuses the redaction.
//! - An image that is not in an image codec is taken out whole when a mark touches it, unless the
//!   pixels under the marks are blank already.
//! - The pictures read for one redaction are bounded in number and in bytes, and each copy is
//!   compressed as soon as it is painted, so that one picture at a time is held decoded.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::{
    bounds_of, deref_obj, dict_at, dict_at_mut, hits_inclusive, list_slot, resources_holder,
    stored::{self, Codec},
};
use crate::model::{Matrix, PdfRect};

/// Marks an image this module painted, so that a later mark paints it again.
const PAINTED: &[u8] = b"RKPainted";
/// Most pixels of an image that is decoded.
const MAX_PIXELS: usize = 1 << 26;
const BAD_JPEG: &str = "JPEG image that cannot be read";
const BAD_IMAGE: &str = "image that cannot be read";

/// Most places under marks whose picture is read in one redaction.
const MAX_PLACES: usize = 4096;
/// Most decoded bytes of pictures read for those places, 1.5 GiB: every copy, the file written
/// and its reading back are held at once. About fifteen colour pages scanned at 600 dpi.
const MAX_BYTES: u64 = 3 << 29;

/// A part of an image's unit square: `[left, bottom, right, top]`.
pub(super) type Area = [f64; 4];

/// What a place that draws an image needs.
pub(super) enum Touch {
    Clear,
    Paint(Vec<Area>),
    Remove,
    Refuse(&'static str),
    /// The pictures under the marks are past what one redaction reads.
    OverBudget,
}

/// What the pictures under marks may still cost, over the whole document.
pub(super) struct Budget {
    places: usize,
    bytes: u64,
}

impl Budget {
    pub(super) fn new() -> Budget {
        Budget {
            places: MAX_PLACES,
            bytes: MAX_BYTES,
        }
    }

    /// Takes one place of `bytes`; false when there is none left.
    fn take(&mut self, bytes: u64) -> bool {
        let (Some(places), Some(left)) =
            (self.places.checked_sub(1), self.bytes.checked_sub(bytes))
        else {
            self.places = 0;
            return false;
        };
        self.places = places;
        self.bytes = left;
        true
    }
}

fn image_bounds(ctm: Matrix) -> Option<PdfRect> {
    let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|p| ctm.transform(p));
    bounds_of(&corners)
}

/// The parts of an image placed by `ctm` that `rects` cover, or `None` when that cannot be told.
fn covered(ctm: Matrix, rects: &[PdfRect]) -> Option<Vec<Area>> {
    let determinant = ctm.a * ctm.d - ctm.b * ctm.c;
    if !determinant.is_finite() || determinant.abs() < 1e-9 {
        return None;
    }
    let bounds = image_bounds(ctm)?;
    let inside = |(x, y): (f64, f64)| {
        let (dx, dy) = (x - ctm.e, y - ctm.f);
        (
            (ctm.d * dx - ctm.c * dy) / determinant,
            (ctm.a * dy - ctm.b * dx) / determinant,
        )
    };
    let mut areas = Vec::new();
    for rect in rects.iter().filter(|rect| rect.intersects(bounds)) {
        let (x, y) = (rect.x + rect.width, rect.y + rect.height);
        let corners = [(rect.x, rect.y), (x, rect.y), (x, y), (rect.x, y)].map(inside);
        let part = bounds_of(&corners)?;
        let area = [
            part.x.max(0.0),
            part.y.max(0.0),
            (part.x + part.width).min(1.0),
            (part.y + part.height).min(1.0),
        ];
        if area[2] > area[0] && area[3] > area[1] {
            areas.push(area);
        }
    }
    Some(areas)
}

fn stream_of(doc: &Document, id: ObjectId) -> Option<&Stream> {
    doc.get_object(id).ok()?.as_stream().ok()
}

/// The bytes reading `stream` costs: what its samples and those of its masks decode to, by what
/// their dictionaries say, or what it stores where that is more. A painted copy is never stored as
/// more than it decodes to, so the check of a written file counts a place as the redaction did, or
/// less.
fn cost(doc: &Document, stream: &Stream, depth: u8) -> u64 {
    let number = |key: &[u8]| {
        integer(doc, &stream.dict, key)
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0)
    };
    let (components, bits) = if is_stencil(doc, &stream.dict) {
        (1, 1)
    } else {
        let space = stream.dict.get(b"ColorSpace").ok();
        let components = space.and_then(|space| components(doc, space));
        let bits = number(b"BitsPerComponent");
        (
            components.map_or(4, |n| n as u64),
            if bits == 0 { 8 } else { bits },
        )
    };
    let decoded = number(b"Width")
        .saturating_mul(number(b"Height"))
        .saturating_mul(components)
        .saturating_mul(bits)
        / 8;
    let mut total = decoded.max(stream.content.len() as u64);
    if depth < 1 {
        for key in MASKS {
            let mask = stream.dict.get(key).and_then(Object::as_reference).ok();
            if let Some(mask) = mask.and_then(|mask| stream_of(doc, mask)) {
                total = total.saturating_add(cost(doc, mask, depth + 1));
            }
        }
    }
    total
}

/// What drawing image `id` at `ctm` needs. A place whose picture has to be read takes from
/// `budget` first.
pub(super) fn touch(
    doc: &Document,
    id: Option<ObjectId>,
    ctm: Matrix,
    rects: &[PdfRect],
    budget: &mut Budget,
) -> Touch {
    if !image_bounds(ctm).is_some_and(|b| hits_inclusive(rects, &b)) {
        return Touch::Clear;
    }
    let Some((id, stream)) = id.and_then(|id| Some((id, stream_of(doc, id)?))) else {
        return Touch::Remove;
    };
    let areas = covered(ctm, rects);
    let read = areas.as_ref().is_some_and(|areas| !areas.is_empty());
    if read && !budget.take(cost(doc, stream, 0)) {
        return Touch::OverBudget;
    }
    let Some(codec) = stored::codec_of(stream) else {
        return match areas {
            Some(areas) if !areas.is_empty() => {
                if is_blank(doc, id, &areas, 0) {
                    Touch::Clear
                } else if stream.dict.has(PAINTED) {
                    Touch::Paint(areas)
                } else {
                    Touch::Remove
                }
            }
            _ => Touch::Remove,
        };
    };
    match areas {
        None => Touch::Refuse(codec.label()),
        Some(areas) if areas.is_empty() => Touch::Clear,
        Some(areas) if codec == Codec::Jpeg => match paintable_jpeg(doc, stream) {
            Ok(_) => Touch::Paint(areas),
            Err(kind) => Touch::Refuse(kind),
        },
        Some(_) => Touch::Refuse(codec.label()),
    }
}

// ---------------------------------------------------------------------------------------------
// Samples
// ---------------------------------------------------------------------------------------------

/// How the samples of an image lie.
#[derive(Clone, Copy)]
struct Layout {
    width: usize,
    height: usize,
    components: usize,
    bits: usize,
}

impl Layout {
    fn stride(self) -> usize {
        (self.width * self.components * self.bits).div_ceil(8)
    }
}

fn integer(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<i64> {
    deref_obj(doc, dict.get(key).ok()?)?.as_i64().ok()
}

fn size(doc: &Document, dict: &Dictionary) -> Option<(usize, usize)> {
    let width = usize::try_from(integer(doc, dict, b"Width")?).ok()?;
    let height = usize::try_from(integer(doc, dict, b"Height")?).ok()?;
    let pixels = width.checked_mul(height)?;
    (pixels > 0 && pixels <= MAX_PIXELS).then_some((width, height))
}

/// The components of one pixel in colour space `space`.
fn components(doc: &Document, space: &Object) -> Option<usize> {
    let named = |name: &[u8]| match name {
        b"DeviceGray" | b"CalGray" => Some(1),
        b"DeviceRGB" | b"CalRGB" | b"Lab" => Some(3),
        b"DeviceCMYK" => Some(4),
        _ => None,
    };
    match deref_obj(doc, space)? {
        Object::Name(name) => named(name),
        Object::Array(parts) => {
            let family = parts.first()?.as_name().ok()?;
            match family {
                b"Indexed" | b"Separation" => Some(1),
                b"ICCBased" => {
                    let profile = deref_obj(doc, parts.get(1)?)?.as_stream().ok()?;
                    usize::try_from(integer(doc, &profile.dict, b"N")?)
                        .ok()
                        .filter(|n| matches!(n, 1 | 3 | 4))
                }
                b"DeviceN" => {
                    let names = deref_obj(doc, parts.get(1)?)?.as_array().ok()?;
                    (1..=32).contains(&names.len()).then_some(names.len())
                }
                other => named(other),
            }
        }
        _ => None,
    }
}

fn is_stencil(doc: &Document, dict: &Dictionary) -> bool {
    dict.get(b"ImageMask")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .is_some_and(|o| o.as_bool().unwrap_or(false))
}

/// A JPEG that can be decoded and painted: its picture data and layout.
fn paintable_jpeg(doc: &Document, stream: &Stream) -> Result<(Vec<u8>, Layout), &'static str> {
    let coded = stored::coded(stream).ok_or(BAD_JPEG)?;
    let (data, frame) = jpeg(&coded.data).ok_or(BAD_JPEG)?;
    match frame.components {
        1 | 3 => {}
        4 => return Err("CMYK JPEG image"),
        _ => return Err(BAD_JPEG),
    }
    if frame.precision != 8 {
        return Err("JPEG image with more than 8 bits per colour");
    }
    let untransformed = coded.parameters.as_ref().is_some_and(|parameters| {
        parameters
            .get(b"ColorTransform")
            .and_then(Object::as_i64)
            .is_ok_and(|transform| transform == 0)
    });
    if frame.components == 3 && untransformed && !frame.adobe && frame.ids != b"RGB" {
        return Err("JPEG image with an unusual colour transform");
    }
    if size(doc, &stream.dict) != Some((frame.width, frame.height)) || is_stencil(doc, &stream.dict)
    {
        return Err(BAD_JPEG);
    }
    let space = stream.dict.get(b"ColorSpace").ok();
    if space.and_then(|space| components(doc, space)) != Some(frame.components) {
        return Err(BAD_JPEG);
    }
    let layout = Layout {
        width: frame.width,
        height: frame.height,
        components: frame.components,
        bits: 8,
    };
    Ok((data, layout))
}

/// The samples of `stream`, row by row.
fn samples(doc: &Document, stream: &Stream) -> Result<(Vec<u8>, Layout), &'static str> {
    match stored::codec_of(stream) {
        Some(Codec::Jpeg) => {
            let (data, layout) = paintable_jpeg(doc, stream)?;
            let picture = image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg)
                .map_err(|_| BAD_JPEG)?;
            let color = match layout.components {
                1 => image::ColorType::L8,
                _ => image::ColorType::Rgb8,
            };
            let bytes = picture.as_bytes();
            if picture.color() != color || bytes.len() != layout.stride() * layout.height {
                return Err(BAD_JPEG);
            }
            Ok((bytes.to_vec(), layout))
        }
        Some(codec) => Err(codec.label()),
        None => {
            let (width, height) = size(doc, &stream.dict).ok_or(BAD_IMAGE)?;
            let stencil = is_stencil(doc, &stream.dict);
            let (components, bits) = if stencil {
                (1, 1)
            } else {
                let space = stream.dict.get(b"ColorSpace").ok();
                let components = space
                    .and_then(|space| components(doc, space))
                    .ok_or(BAD_IMAGE)?;
                let bits = integer(doc, &stream.dict, b"BitsPerComponent")
                    .filter(|bits| matches!(bits, 1 | 2 | 4 | 8 | 16))
                    .ok_or(BAD_IMAGE)?;
                (components, bits as usize)
            };
            let layout = Layout {
                width,
                height,
                components,
                bits,
            };
            let length = layout.stride() * height;
            // No more than the dictionary says, with room for a predictor and the filters around.
            let limit = (length + height) * 2 + 4096;
            let mut data = stored::decoded_within(stream, limit.min(stored::MAX_IMAGE_BYTES))
                .ok_or(BAD_IMAGE)?;
            if data.len() < length {
                return Err(BAD_IMAGE);
            }
            data.truncate(length);
            Ok((data, layout))
        }
    }
}

/// Calls `visit` with each byte, and the bits of it, that belong to a pixel inside `areas`.
fn each_covered(layout: Layout, areas: &[Area], mut visit: impl FnMut(usize, u8)) {
    let (width, height) = (layout.width as f64, layout.height as f64);
    let pixel = layout.components * layout.bits;
    for area in areas {
        let left = (area[0] * width).floor().max(0.0) as usize;
        let right = ((area[2] * width).ceil().max(0.0) as usize).min(layout.width);
        // The first row of samples is the top of the unit square.
        let top = ((1.0 - area[3]) * height).floor().max(0.0) as usize;
        let bottom = (((1.0 - area[1]) * height).ceil().max(0.0) as usize).min(layout.height);
        let (from, to) = (left * pixel, right * pixel);
        if from >= to {
            continue;
        }
        for row in top..bottom {
            for byte in from / 8..=(to - 1) / 8 {
                let low = from.saturating_sub(byte * 8);
                let high = (to - byte * 8).min(8);
                let mask = (0xFFu8 >> low) & ((0xFFu16 << (8 - high)) as u8);
                visit(row * layout.stride() + byte, mask);
            }
        }
    }
}

/// The images that say which pixels of `dict`'s image show.
const MASKS: [&[u8]; 2] = [b"SMask", b"Mask"];

/// True when the image and its masks hold nothing but zero inside `areas`.
fn is_blank(doc: &Document, id: ObjectId, areas: &[Area], depth: u8) -> bool {
    let Some(stream) = stream_of(doc, id) else {
        return false;
    };
    if depth > 1
        || stored::codec_of(stream).is_some()
        || stream.dict.has(b"Alternates")
        || stream.dict.has(b"OPI")
    {
        return false;
    }
    let Ok((data, layout)) = samples(doc, stream) else {
        return false;
    };
    let mut blank = true;
    each_covered(layout, areas, |byte, mask| blank &= data[byte] & mask == 0);
    blank
        && MASKS.iter().all(|key| match stream.dict.get(key) {
            Ok(Object::Reference(mask)) => is_blank(doc, *mask, areas, depth + 1),
            Ok(Object::Stream(_)) => false,
            _ => true,
        })
}

/// A copy of image `id` with everything inside `areas` overwritten, its masks likewise. The error
/// says what kind of picture could not be painted.
pub(super) fn painted_copy(
    doc: &mut Document,
    id: ObjectId,
    areas: &[Area],
) -> Result<ObjectId, &'static str> {
    paint(doc, id, areas, 0)
}

fn paint(
    doc: &mut Document,
    id: ObjectId,
    areas: &[Area],
    depth: u8,
) -> Result<ObjectId, &'static str> {
    if depth > 1 {
        return Err(BAD_IMAGE);
    }
    let stream = stream_of(doc, id).cloned().ok_or(BAD_IMAGE)?;
    let (mut data, layout) = samples(doc, &stream)?;
    each_covered(layout, areas, |byte, mask| data[byte] &= !mask);
    let mut dict = stream.dict.clone();
    for key in [
        &b"Filter"[..],
        b"DecodeParms",
        b"Alternates",
        b"Metadata",
        b"OPI",
        b"ID",
        b"Name",
        b"SMaskInData",
    ] {
        dict.remove(key);
    }
    dict.set("BitsPerComponent", layout.bits as i64);
    dict.set(PAINTED, true);
    for key in MASKS {
        match dict.get(key) {
            Ok(Object::Reference(mask)) => {
                let mask = *mask;
                let copy = paint(doc, mask, areas, depth + 1)?;
                dict.set(key, copy);
            }
            Ok(Object::Stream(_)) => return Err(BAD_IMAGE),
            _ => {}
        }
    }
    let mut copy = Stream::new(dict, data);
    // At once: the next picture is decoded with this one compressed.
    copy.compress().map_err(|_| BAD_IMAGE)?;
    Ok(doc.add_object(copy))
}

/// Lists `image` among the XObjects of the page under a new name.
pub(super) fn name_on_page(
    doc: &mut Document,
    page_id: ObjectId,
    image: ObjectId,
) -> Option<Vec<u8>> {
    let holder = resources_holder(doc, page_id)?;
    let slot = list_slot(doc, holder, b"XObject")?;
    let list = dict_at(doc, &slot)?;
    let name = (0..=list.len())
        .map(|n| format!("RkI{}-{n}", image.0).into_bytes())
        .find(|name| !list.has(name))?;
    dict_at_mut(doc, &slot)?.set(name.clone(), image);
    Some(name)
}

// ---------------------------------------------------------------------------------------------
// What is picture in a codec's data
// ---------------------------------------------------------------------------------------------

/// `data` of `codec` without what is not picture, or `None` when it cannot be read.
pub(super) fn picture_only(codec: Codec, data: &[u8]) -> Option<Vec<u8>> {
    match codec {
        Codec::Jpeg => jpeg(data).map(|(data, _)| data),
        Codec::Jpx => jpx(data),
        Codec::Jbig2 => jbig2_without_extensions(data),
        Codec::Fax => Some(data.to_vec()),
    }
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// What the frame header of a JPEG says.
struct Frame {
    width: usize,
    height: usize,
    precision: u8,
    components: usize,
    ids: Vec<u8>,
    /// An Adobe marker says how the colours are transformed.
    adobe: bool,
}

fn frame(body: &[u8]) -> Option<Frame> {
    let components = usize::from(*body.get(5)?);
    if body.len() != 6 + 3 * components {
        return None;
    }
    Some(Frame {
        width: usize::from(be16(body, 3)?),
        height: usize::from(be16(body, 1)?),
        precision: body[0],
        components,
        ids: body[6..].chunks(3).map(|c| c[0]).collect(),
        adobe: false,
    })
}

/// True when the segment is exactly its Huffman tables.
fn huffman_tables(body: &[u8]) -> bool {
    let mut at = 0;
    while at < body.len() {
        let Some(counts) = body.get(at + 1..at + 17) else {
            return false;
        };
        at += 17 + counts.iter().map(|&n| usize::from(n)).sum::<usize>();
    }
    at == body.len()
}

/// True when the segment is exactly its quantisation tables.
fn quantisation_tables(body: &[u8]) -> bool {
    let mut at = 0;
    while let Some(&head) = body.get(at) {
        if head >> 4 > 1 {
            return false;
        }
        at += 1 + 64 * (usize::from(head >> 4) + 1);
    }
    at == body.len()
}

/// A JPEG of its frame, tables and scans, with the JFIF header without its thumbnail, the ICC
/// profile and the Adobe marker. No other application segment, no comment, nothing after the end.
fn jpeg(data: &[u8]) -> Option<(Vec<u8>, Frame)> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut out = vec![0xFF, 0xD8];
    let mut at = 2;
    let (mut header, mut adobe, mut scans) = (None, false, 0usize);
    loop {
        if *data.get(at)? != 0xFF {
            return None;
        }
        while *data.get(at)? == 0xFF {
            at += 1;
        }
        let marker = data[at];
        at += 1;
        if marker == 0xD9 {
            out.extend([0xFF, 0xD9]);
            break;
        }
        let length = usize::from(be16(data, at)?);
        let body = data.get(at + 2..at + length)?;
        at += length;
        let kept: Option<Vec<u8>> = match marker {
            0xE0 => (body.len() >= 14 && body.starts_with(b"JFIF\0"))
                .then(|| [&body[..12], &[0, 0]].concat()),
            0xE2 => body.starts_with(b"ICC_PROFILE\0").then(|| body.to_vec()),
            0xEE => (body.len() >= 12 && body.starts_with(b"Adobe")).then(|| {
                adobe = true;
                body[..12].to_vec()
            }),
            0xE1 | 0xE3..=0xED | 0xEF | 0xFE => None,
            0xC0..=0xC2 => {
                header = Some(frame(body)?);
                Some(body.to_vec())
            }
            0xC4 if huffman_tables(body) => Some(body.to_vec()),
            0xDB if quantisation_tables(body) => Some(body.to_vec()),
            0xDC | 0xDD if body.len() == 2 => Some(body.to_vec()),
            0xDA if body.len() == 4 + 2 * usize::from(*body.first()?) => Some(body.to_vec()),
            _ => return None,
        };
        if let Some(kept) = kept {
            out.extend([0xFF, marker]);
            out.extend(u16::try_from(kept.len() + 2).ok()?.to_be_bytes());
            out.extend(kept);
        }
        if marker == 0xDA {
            let start = at;
            loop {
                if *data.get(at)? != 0xFF {
                    at += 1;
                    continue;
                }
                match *data.get(at + 1)? {
                    0x00 | 0xD0..=0xD7 => at += 2,
                    _ => break,
                }
            }
            out.extend_from_slice(&data[start..at]);
            scans += 1;
        }
    }
    let mut header = header.filter(|_| scans > 0)?;
    header.adobe = adobe;
    Some((out, header))
}

/// The boxes of a JPEG 2000 file, by type and content.
fn boxes(data: &[u8]) -> Option<Vec<([u8; 4], &[u8])>> {
    let mut at = 0;
    let mut out = Vec::new();
    while at < data.len() {
        let kind: [u8; 4] = data.get(at + 4..at + 8)?.try_into().ok()?;
        let (head, length) = match be32(data, at)? {
            0 => (8, data.len() - at),
            1 => {
                let long = u64::from_be_bytes(data.get(at + 8..at + 16)?.try_into().ok()?);
                (16, usize::try_from(long).ok()?)
            }
            length => (8, usize::try_from(length).ok()?),
        };
        if length < head {
            return None;
        }
        out.push((kind, data.get(at + head..at.checked_add(length)?)?));
        at += length;
    }
    Some(out)
}

fn push_box(out: &mut Vec<u8>, kind: &[u8; 4], content: &[u8]) -> Option<()> {
    out.extend(u32::try_from(content.len() + 8).ok()?.to_be_bytes());
    out.extend(kind);
    out.extend(content);
    Some(())
}

const BRANDS: [&[u8]; 3] = [b"jp2 ", b"jpx ", b"jpxb"];

/// A JPEG 2000 file of its signature, file type, header and code stream boxes.
fn jpx(data: &[u8]) -> Option<Vec<u8>> {
    if data.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
        return code_stream(data);
    }
    let all = boxes(data)?;
    let (first, signature) = all.first()?;
    if first != b"jP  " || *signature != [0x0D, 0x0A, 0x87, 0x0A] {
        return None;
    }
    let mut out = Vec::new();
    push_box(&mut out, first, signature)?;
    let (mut header, mut stream) = (false, false);
    for (kind, content) in &all[1..] {
        match kind {
            b"ftyp" => {
                let brand = content.get(..4)?;
                let brand = if BRANDS.contains(&brand) {
                    brand
                } else {
                    &b"jp2 "[..]
                };
                let mut kept = [brand, &[0; 4]].concat();
                for other in content.get(8..)?.as_chunks::<4>().0 {
                    if BRANDS.contains(&other.as_slice()) {
                        kept.extend(other);
                    }
                }
                push_box(&mut out, kind, &kept)?;
            }
            b"jp2h" => {
                let mut kept = Vec::new();
                for (part, value) in boxes(content)? {
                    match &part {
                        b"ihdr" | b"bpcc" | b"colr" | b"pclr" | b"cmap" | b"cdef" => {
                            push_box(&mut kept, &part, value)?;
                        }
                        b"res " => {
                            let mut inner = Vec::new();
                            for (unit, value) in boxes(value)? {
                                if (&unit == b"resc" || &unit == b"resd") && value.len() == 10 {
                                    push_box(&mut inner, &unit, value)?;
                                }
                            }
                            push_box(&mut kept, &part, &inner)?;
                        }
                        _ => {}
                    }
                }
                push_box(&mut out, kind, &kept)?;
                header = true;
            }
            b"jp2c" => {
                push_box(&mut out, kind, &code_stream(content)?)?;
                stream = true;
            }
            _ => {}
        }
    }
    (header && stream).then_some(out)
}

/// The marker segments a code stream header may hold.
fn header_marker(marker: u16) -> bool {
    matches!(marker, 0xFF50..=0xFF53 | 0xFF55..=0xFF61 | 0xFF63 | 0xFF64)
}

/// A JPEG 2000 code stream without comments, without the optional length tables that a removed
/// comment would make wrong, and with nothing after its end.
fn code_stream(data: &[u8]) -> Option<Vec<u8>> {
    if !data.starts_with(&[0xFF, 0x4F]) {
        return None;
    }
    let mut out = vec![0xFF, 0x4F];
    let mut at = 2;
    while be16(data, at)? != 0xFF90 {
        let marker = be16(data, at)?;
        let length = usize::from(be16(data, at + 2)?);
        if !header_marker(marker) || length < 2 {
            return None;
        }
        let segment = data.get(at..at + 2 + length)?;
        if !matches!(marker, 0xFF55 | 0xFF57 | 0xFF64) {
            out.extend_from_slice(segment);
        }
        at += 2 + length;
    }
    loop {
        match be16(data, at)? {
            0xFFD9 => {
                out.extend([0xFF, 0xD9]);
                return Some(out);
            }
            0xFF90 => {}
            _ => return None,
        }
        if be16(data, at + 2)? != 10 {
            return None;
        }
        let start = at;
        let part = usize::try_from(be32(data, at + 6)?).ok()?;
        let tile = data.get(at + 4..at + 6)?;
        let order = data.get(at + 10..at + 12)?;
        at += 12;
        let mut header = Vec::new();
        while be16(data, at)? != 0xFF93 {
            let marker = be16(data, at)?;
            let length = usize::from(be16(data, at + 2)?);
            if !header_marker(marker) || length < 2 {
                return None;
            }
            let segment = data.get(at..at + 2 + length)?;
            if marker != 0xFF64 {
                header.extend_from_slice(segment);
            }
            at += 2 + length;
        }
        at += 2;
        let end = if part == 0 {
            at + data.get(at..)?.windows(2).position(|w| w == [0xFF, 0xD9])?
        } else {
            start.checked_add(part)?
        };
        let body = data.get(at..end)?;
        let length = u32::try_from(14 + header.len() + body.len()).ok()?;
        out.extend([0xFF, 0x90, 0x00, 0x0A]);
        out.extend_from_slice(tile);
        out.extend(length.to_be_bytes());
        out.extend_from_slice(order);
        out.extend(header);
        out.extend([0xFF, 0x93]);
        out.extend_from_slice(body);
        at = end;
    }
}

/// JBIG2 segments without extension and profile segments.
pub(super) fn jbig2_without_extensions(data: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    let mut out = Vec::new();
    let mut dropped = Vec::new();
    while at < data.len() {
        let start = at;
        let number = be32(data, at)?;
        let flags = *data.get(at + 4)?;
        at += 5;
        let count = match *data.get(at)? >> 5 {
            short @ 0..=4 => {
                at += 1;
                usize::from(short)
            }
            7 => {
                let count = usize::try_from(be32(data, at)? & 0x1FFF_FFFF).ok()?;
                at += 4 + (count + 1).div_ceil(8);
                count
            }
            _ => return None,
        };
        let width = match number {
            0..=256 => 1,
            257..=65_536 => 2,
            _ => 4,
        };
        let referred = data.get(at..at.checked_add(count.checked_mul(width)?)?)?;
        at += referred.len();
        at += if flags & 0x40 != 0 { 4 } else { 1 };
        let length = be32(data, at)?;
        at += 4;
        if length == u32::MAX {
            return None;
        }
        let end = at.checked_add(usize::try_from(length).ok()?)?;
        data.get(at..end)?;
        let kind = flags & 0x3F;
        let kept = match kind {
            52 | 62 => false,
            0 | 4 | 6 | 7 | 16 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 | 53 => true,
            48 if length == 19 => true,
            49 | 51 if length == 0 => true,
            50 if length == 4 => true,
            _ => return None,
        };
        if kept {
            let refers_to_dropped = referred.chunks(width).any(|r| {
                let segment = r.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b));
                dropped.contains(&segment)
            });
            if refers_to_dropped {
                return None;
            }
            out.extend_from_slice(&data[start..end]);
        } else {
            dropped.push(number);
        }
        at = end;
        if kind == 51 {
            break;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use image::{ExtendedColorType, ImageEncoder};
    use lopdf::dictionary;

    use super::*;

    #[test]
    fn a_painted_copy_costs_what_its_source_did() {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
            .write_image(&[128u8; 64 * 64], 64, 64, ExtendedColorType::L8)
            .unwrap();
        let mut doc = Document::with_version("1.7");
        let source = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 64, "Height" => 64,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
            },
            jpeg,
        ));
        let copy = painted_copy(&mut doc, source, &[[0.0, 0.0, 0.5, 0.5]]).unwrap();
        let of = |id| cost(&doc, stream_of(&doc, id).unwrap(), 0);
        assert_eq!(of(source), 64 * 64);
        assert_eq!(of(copy), of(source));
    }
}
