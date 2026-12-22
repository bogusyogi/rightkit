//! Read-only camera details (Exif) from untrusted image bytes. The reader walks only the structures
//! it needs: the JPEG APP1 segment, the TIFF header (TIFF files and the TIFF block inside HEIF Exif
//! items), IFD0, the Exif sub-IFD and the GPS sub-IFD. Every offset and length is checked against the
//! file, and every loop has a fixed cap, so a damaged or hostile file cannot make the reader allocate
//! or loop without bound.
//!
//! Malformed metadata reads as no details. The location is a separate function so the viewer only
//! reads it after the user asks for it.

use serde::Serialize;

const MAX_ENTRIES: usize = 256;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_TEXT_CHARS: usize = 128;
const MAX_JPEG_SEGMENTS: usize = 512;
const MAX_BOXES: usize = 512;
const MAX_ITEMS: usize = 512;
const MAX_EXTENTS: usize = 16;

/// Camera and capture details. Location is deliberately absent; see [`read_location`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct CameraDetails {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    /// Capture date and time as `YYYY-MM-DD HH:MM:SS`, when the camera wrote it.
    pub captured_at: Option<String>,
    /// Shutter speed, for example `1/125 s`.
    pub exposure: Option<String>,
    /// Aperture, for example `f/2.8`.
    pub aperture: Option<String>,
    pub iso: Option<u32>,
    /// Focal length, for example `50 mm`.
    pub focal_length: Option<String>,
}

/// A position from the image's GPS block, in signed decimal degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct GeoPoint {
    pub latitude: f64,
    pub longitude: f64,
}

/// Read the camera details. Returns empty details when the file has no readable Exif.
pub fn read_camera_details(bytes: &[u8]) -> CameraDetails {
    let mut details = CameraDetails::default();
    let Some(tiff) = tiff_block(bytes).and_then(Tiff::new) else {
        return details;
    };
    let Some(ifd0) = tiff.ifd_at_header_offset() else {
        return details;
    };
    let mut date_time = None;
    for entry in &ifd0 {
        match entry.tag {
            0x010F => details.make = tiff.text(entry),
            0x0110 => details.model = tiff.text(entry),
            0x0132 => date_time = tiff.text(entry),
            _ => {}
        }
    }
    let mut date_original = None;
    let exif_offset = ifd0
        .iter()
        .find(|e| e.tag == 0x8769)
        .and_then(|e| tiff.uint(e))
        .and_then(|at| usize::try_from(at).ok());
    if let Some(exif_at) = exif_offset {
        for entry in tiff.ifd(exif_at) {
            match entry.tag {
                0x829A => details.exposure = tiff.rational(&entry, 0).and_then(format_exposure),
                0x829D => details.aperture = tiff.rational(&entry, 0).and_then(format_aperture),
                0x8827 => details.iso = tiff.uint(&entry),
                0x920A => details.focal_length = tiff.rational(&entry, 0).and_then(format_focal),
                0x9003 => date_original = tiff.text(&entry),
                0xA434 => details.lens = tiff.text(&entry),
                _ => {}
            }
        }
    }
    details.captured_at = date_original.or(date_time).map(normalize_date);
    details
}

/// Read the GPS position, if the file carries one with valid coordinates.
pub fn read_location(bytes: &[u8]) -> Option<GeoPoint> {
    let tiff = tiff_block(bytes).and_then(Tiff::new)?;
    let ifd0 = tiff.ifd_at_header_offset()?;
    let gps_at = usize::try_from(tiff.uint(ifd0.iter().find(|e| e.tag == 0x8825)?)?).ok()?;
    let gps = tiff.ifd(gps_at);
    let find = |tag: u16| gps.iter().find(|e| e.tag == tag);
    let lat_ref = find(1).and_then(|e| tiff.text(e)).unwrap_or_default();
    let latitude = coordinate(&tiff, find(2)?)?;
    let lon_ref = find(3).and_then(|e| tiff.text(e)).unwrap_or_default();
    let longitude = coordinate(&tiff, find(4)?)?;
    let latitude = if lat_ref.starts_with('S') {
        -latitude
    } else {
        latitude
    };
    let longitude = if lon_ref.starts_with('W') {
        -longitude
    } else {
        longitude
    };
    (latitude.abs() <= 90.0 && longitude.abs() <= 180.0).then_some(GeoPoint {
        latitude,
        longitude,
    })
}

/// Three unsigned rationals (degrees, minutes, seconds) to decimal degrees.
fn coordinate(tiff: &Tiff<'_>, entry: &Entry) -> Option<f64> {
    if entry.ty != 5 || entry.count != 3 {
        return None;
    }
    let mut parts = [0f64; 3];
    for (index, part) in parts.iter_mut().enumerate() {
        let (numerator, denominator) = tiff.rational(entry, index)?;
        if denominator == 0 {
            return None;
        }
        *part = f64::from(numerator) / f64::from(denominator);
    }
    if parts[1] >= 60.0 || parts[2] >= 60.0 {
        return None;
    }
    Some(parts[0] + parts[1] / 60.0 + parts[2] / 3600.0)
}

/// The TIFF block for each container: the whole file for TIFF, the APP1 payload for JPEG, and the
/// Exif item for HEIF-family files.
fn tiff_block(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.starts_with(b"\xFF\xD8") {
        return jpeg_exif(bytes);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(bytes);
    }
    if bytes.get(4..8) == Some(&b"ftyp"[..]) {
        return heif_exif(bytes);
    }
    None
}

fn jpeg_exif(bytes: &[u8]) -> Option<&[u8]> {
    let mut at = 2usize;
    for _ in 0..MAX_JPEG_SEGMENTS {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        // Fill bytes, standalone markers and restart markers carry no length.
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if matches!(marker, 0x01 | 0xD0..=0xD8) {
            at += 2;
            continue;
        }
        // SOS and EOI end the header segments.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let length = usize::from(read_be(bytes, at + 2, 2)? as u16);
        if length < 2 {
            return None;
        }
        let body = bytes.get(at + 4..at.checked_add(2 + length)?)?;
        if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
            return body.get(6..);
        }
        at += 2 + length;
    }
    None
}

/// The Exif item of a HEIF-family file: its payload starts with a 4-byte offset to the TIFF header.
fn heif_exif(bytes: &[u8]) -> Option<&[u8]> {
    let (meta_start, meta_end) = find_box(bytes, 0, bytes.len(), b"meta")?;
    // `meta` is a full box: four bytes of version and flags precede its children.
    let children = (meta_start.checked_add(4)?, meta_end);
    let iinf = find_box(bytes, children.0, children.1, b"iinf")?;
    let item_id = find_exif_item(bytes, iinf)?;
    let iloc = find_box(bytes, children.0, children.1, b"iloc")?;
    let (offset, length) = item_extent(bytes, iloc, item_id)?;
    let item = bytes.get(offset..offset.checked_add(length)?)?;
    let tiff_offset = usize::try_from(read_be(item, 0, 4)?).ok()?;
    item.get(4usize.checked_add(tiff_offset)?..)
}

/// The item id of the first `Exif` item in an `iinf` body.
fn find_exif_item(bytes: &[u8], (start, end): (usize, usize)) -> Option<u32> {
    let version = *bytes.get(start)?;
    // `iinf` is a full box with an entry count of 16 bits (version 0) or 32 bits.
    let mut at = start.checked_add(4 + if version == 0 { 2 } else { 4 })?;
    for _ in 0..MAX_BOXES {
        if at >= end {
            break;
        }
        let (kind, body_start, body_end, next) = box_at(bytes, at, end)?;
        if &kind == b"infe" {
            let infe_version = *bytes.get(body_start)?;
            if infe_version >= 2 {
                let id_len = if infe_version == 2 { 2 } else { 4 };
                let id_at = body_start + 4;
                // After the id comes a 16-bit protection index, then the four-character type.
                let item_type = bytes.get(id_at + id_len + 2..id_at + id_len + 6)?;
                if item_type == b"Exif" && id_at + id_len <= body_end {
                    return u32::try_from(read_be(bytes, id_at, id_len)?).ok();
                }
            }
        }
        at = next;
    }
    None
}

/// The single extent of `item_id` in an `iloc` body, as an absolute (offset, length) pair. Items
/// stored in another construction method, or split over several extents, are refused.
fn item_extent(bytes: &[u8], (start, end): (usize, usize), item_id: u32) -> Option<(usize, usize)> {
    let version = *bytes.get(start)?;
    let sizes = *bytes.get(start + 4)?;
    let base_sizes = *bytes.get(start + 5)?;
    let offset_size = usize::from(sizes >> 4);
    let length_size = usize::from(sizes & 0x0F);
    let base_size = usize::from(base_sizes >> 4);
    let index_size = if version == 1 || version == 2 {
        usize::from(base_sizes & 0x0F)
    } else {
        0
    };
    let id_size = if version < 2 { 2 } else { 4 };
    let mut at = start + 6;
    let count = read_be(bytes, at, if version < 2 { 2 } else { 4 })?;
    at += if version < 2 { 2 } else { 4 };
    for _ in 0..usize::try_from(count).ok()?.min(MAX_ITEMS) {
        let id = u32::try_from(read_be(bytes, at, id_size)?).ok()?;
        at += id_size;
        let mut construction_method = 0u64;
        if version == 1 || version == 2 {
            construction_method = read_be(bytes, at, 2)? & 0x0F;
            at += 2;
        }
        at += 2; // data reference index
        let base = read_be(bytes, at, base_size)?;
        at += base_size;
        let extent_count = usize::try_from(read_be(bytes, at, 2)?).ok()?;
        at += 2;
        if extent_count > MAX_EXTENTS || at > end {
            return None;
        }
        let mut first = None;
        for index in 0..extent_count {
            at += index_size;
            let offset = read_be(bytes, at, offset_size)?;
            at += offset_size;
            let length = read_be(bytes, at, length_size)?;
            at += length_size;
            if index == 0 {
                first = Some((offset, length));
            }
        }
        if id == item_id {
            if construction_method != 0 || extent_count != 1 {
                return None;
            }
            let (offset, length) = first?;
            let absolute = usize::try_from(base.checked_add(offset)?).ok()?;
            let length = usize::try_from(length).ok()?;
            return Some((absolute, length));
        }
    }
    None
}

/// First child box of `kind` between `start` and `end`, as its body range.
fn find_box(bytes: &[u8], start: usize, end: usize, kind: &[u8; 4]) -> Option<(usize, usize)> {
    let mut at = start;
    for _ in 0..MAX_BOXES {
        if at >= end {
            return None;
        }
        let (found, body_start, body_end, next) = box_at(bytes, at, end)?;
        if &found == kind {
            return Some((body_start, body_end));
        }
        at = next;
    }
    None
}

/// The box at `at` that must end by `limit`: (type, body start, body end, next box start).
fn box_at(bytes: &[u8], at: usize, limit: usize) -> Option<([u8; 4], usize, usize, usize)> {
    let size32 = read_be(bytes, at, 4)?;
    let kind: [u8; 4] = bytes.get(at + 4..at + 8)?.try_into().ok()?;
    let (header, size) = match size32 {
        0 => (8usize, limit.checked_sub(at)?),
        1 => (16usize, usize::try_from(read_be(bytes, at + 8, 8)?).ok()?),
        n => (8usize, usize::try_from(n).ok()?),
    };
    let next = at.checked_add(size)?;
    if size < header || next > limit {
        return None;
    }
    Some((kind, at + header, next, next))
}

/// Big-endian integer of `len` bytes (at most eight) at `at`.
fn read_be(bytes: &[u8], at: usize, len: usize) -> Option<u64> {
    if len > 8 {
        return None;
    }
    let raw = bytes.get(at..at.checked_add(len)?)?;
    Some(raw.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)))
}

/// One 12-byte IFD entry. `field` is the absolute offset of its four-byte value field.
struct Entry {
    tag: u16,
    ty: u16,
    count: u32,
    field: usize,
}

/// A TIFF block with its byte order. Every read is bounds-checked against the block.
struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let little = match data.get(0..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let tiff = Self { data, little };
        (tiff.decode16(data.get(2..4)?)? == 42).then_some(tiff)
    }

    fn decode16(&self, raw: &[u8]) -> Option<u16> {
        let bytes: [u8; 2] = raw.get(..2)?.try_into().ok()?;
        Some(if self.little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn decode32(&self, raw: &[u8]) -> Option<u32> {
        let bytes: [u8; 4] = raw.get(..4)?.try_into().ok()?;
        Some(if self.little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn ifd_at_header_offset(&self) -> Option<Vec<Entry>> {
        let at = usize::try_from(self.decode32(self.data.get(4..8)?)?).ok()?;
        Some(self.ifd(at))
    }

    fn ifd(&self, at: usize) -> Vec<Entry> {
        let mut entries = Vec::new();
        let Some(count) = self.data.get(at..at + 2).and_then(|raw| self.decode16(raw)) else {
            return entries;
        };
        for index in 0..usize::from(count).min(MAX_ENTRIES) {
            let base = at + 2 + index * 12;
            let Some(raw) = self.data.get(base..base + 12) else {
                break;
            };
            let (Some(tag), Some(ty), Some(count)) = (
                self.decode16(&raw[0..2]),
                self.decode16(&raw[2..4]),
                self.decode32(&raw[4..8]),
            ) else {
                break;
            };
            entries.push(Entry {
                tag,
                ty,
                count,
                field: base + 8,
            });
        }
        entries
    }

    /// The entry's value bytes: inline when they fit the four-byte field, else at the offset it holds.
    fn value(&self, entry: &Entry) -> Option<&'a [u8]> {
        let unit = match entry.ty {
            1 | 2 | 6 | 7 => 1usize,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let size = unit.checked_mul(usize::try_from(entry.count).ok()?)?;
        if size > MAX_VALUE_BYTES {
            return None;
        }
        let start = if size <= 4 {
            entry.field
        } else {
            usize::try_from(self.decode32(self.data.get(entry.field..entry.field + 4)?)?).ok()?
        };
        self.data.get(start..start.checked_add(size)?)
    }

    /// ASCII text, cut at the first NUL, stripped of control characters and capped in length.
    fn text(&self, entry: &Entry) -> Option<String> {
        if entry.ty != 2 {
            return None;
        }
        let raw = self.value(entry)?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let text: String = String::from_utf8_lossy(&raw[..end])
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_TEXT_CHARS)
            .collect();
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    /// The first value of a SHORT or LONG entry.
    fn uint(&self, entry: &Entry) -> Option<u32> {
        let raw = self.value(entry)?;
        match entry.ty {
            3 => self.decode16(raw).map(u32::from),
            4 => self.decode32(raw),
            _ => None,
        }
    }

    /// Unsigned rational number `index` of a RATIONAL entry.
    fn rational(&self, entry: &Entry, index: usize) -> Option<(u32, u32)> {
        if entry.ty != 5 || index >= usize::try_from(entry.count).ok()? {
            return None;
        }
        let raw = self.value(entry)?;
        let at = index * 8;
        let numerator = self.decode32(raw.get(at..at + 4)?)?;
        let denominator = self.decode32(raw.get(at + 4..at + 8)?)?;
        Some((numerator, denominator))
    }
}

fn format_exposure((numerator, denominator): (u32, u32)) -> Option<String> {
    if numerator == 0 || denominator == 0 {
        return None;
    }
    if numerator == 1 {
        return Some(format!("1/{denominator} s"));
    }
    let seconds = f64::from(numerator) / f64::from(denominator);
    if seconds < 1.0 {
        Some(format!("1/{:.0} s", 1.0 / seconds))
    } else {
        Some(format!("{seconds:.1} s"))
    }
}

fn format_aperture((numerator, denominator): (u32, u32)) -> Option<String> {
    if denominator == 0 {
        return None;
    }
    let value = f64::from(numerator) / f64::from(denominator);
    Some(format!("f/{value:.1}"))
}

fn format_focal((numerator, denominator): (u32, u32)) -> Option<String> {
    if denominator == 0 {
        return None;
    }
    let value = f64::from(numerator) / f64::from(denominator);
    Some(format!("{value:.0} mm"))
}

/// `YYYY:MM:DD HH:MM:SS` (the Exif form) to `YYYY-MM-DD HH:MM:SS`. Anything else is kept as written.
fn normalize_date(text: String) -> String {
    let bytes = text.as_bytes();
    if text.is_ascii() && bytes.len() >= 19 && bytes[4] == b':' && bytes[7] == b':' {
        format!(
            "{}-{}-{}{}",
            &text[..4],
            &text[5..7],
            &text[8..10],
            &text[10..]
        )
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::{format_exposure, normalize_date, read_camera_details, read_location};

    #[test]
    fn exposure_and_date_format() {
        assert_eq!(format_exposure((1, 125)).as_deref(), Some("1/125 s"));
        assert_eq!(format_exposure((2, 1)).as_deref(), Some("2.0 s"));
        assert_eq!(
            normalize_date("2024:05:06 07:08:09".to_string()),
            "2024-05-06 07:08:09"
        );
    }

    #[test]
    fn hostile_bytes_read_as_nothing() {
        let junk = [0xFFu8, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF, 0x00];
        assert_eq!(read_camera_details(&junk), Default::default());
        assert!(read_location(&junk).is_none());
        assert!(read_camera_details(&[]).model.is_none());
    }
}
