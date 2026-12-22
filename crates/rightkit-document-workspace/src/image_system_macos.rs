//! macOS system decoder: ImageIO. Reads TIFF, HEIC and every other format ImageIO knows, and writes a
//! PNG with the EXIF orientation applied. The frameworks are declared directly; no crate is linked.
//!
//! Ownership: every Core Foundation object created here is wrapped in [`Owned`] and released on drop.
//! Objects obtained through a "Get" name (dictionary lookups, ImageIO constants) are not released.

use std::ffi::c_void;

use crate::image_decode::{DecodeError, ImageSize, MAX_OUTPUT_BYTES};

type CfRef = *const c_void;
type CfIndex = isize;

const CF_NUMBER_SINT32: CfIndex = 3;
const CF_NUMBER_SINT64: CfIndex = 4;
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// Opaque `CFDictionaryKeyCallBacks` or `CFDictionaryValueCallBacks`: only the address is used.
#[repr(C)]
struct CfCallBacks {
    _opaque: [u8; 0],
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeDictionaryKeyCallBacks: CfCallBacks;
    static kCFTypeDictionaryValueCallBacks: CfCallBacks;
    static kCFBooleanTrue: CfRef;

    fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: CfIndex) -> CfRef;
    fn CFDataGetLength(data: CfRef) -> CfIndex;
    fn CFDataGetBytePtr(data: CfRef) -> *const u8;
    fn CFDataCreateMutable(allocator: CfRef, capacity: CfIndex) -> CfRef;
    fn CFStringCreateWithBytes(
        allocator: CfRef,
        bytes: *const u8,
        length: CfIndex,
        encoding: u32,
        is_external: u8,
    ) -> CfRef;
    fn CFNumberCreate(allocator: CfRef, number_type: CfIndex, value: *const c_void) -> CfRef;
    fn CFNumberGetValue(number: CfRef, number_type: CfIndex, value: *mut c_void) -> u8;
    fn CFDictionaryCreate(
        allocator: CfRef,
        keys: *const CfRef,
        values: *const CfRef,
        count: CfIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CfRef;
    fn CFDictionaryGetValue(dictionary: CfRef, key: CfRef) -> CfRef;
    fn CFRelease(cf: CfRef);
}

#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: CfRef;
    static kCGImageSourceCreateThumbnailWithTransform: CfRef;
    static kCGImageSourceThumbnailMaxPixelSize: CfRef;
    static kCGImagePropertyPixelWidth: CfRef;
    static kCGImagePropertyPixelHeight: CfRef;

    fn CGImageSourceCreateWithData(data: CfRef, options: CfRef) -> CfRef;
    fn CGImageSourceGetCount(source: CfRef) -> usize;
    fn CGImageSourceCopyPropertiesAtIndex(source: CfRef, index: usize, options: CfRef) -> CfRef;
    fn CGImageSourceCreateThumbnailAtIndex(source: CfRef, index: usize, options: CfRef) -> CfRef;
    fn CGImageDestinationCreateWithData(
        data: CfRef,
        uniform_type: CfRef,
        count: usize,
        options: CfRef,
    ) -> CfRef;
    fn CGImageDestinationAddImage(destination: CfRef, image: CfRef, properties: CfRef);
    fn CGImageDestinationFinalize(destination: CfRef) -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGImageGetWidth(image: CfRef) -> usize;
    fn CGImageGetHeight(image: CfRef) -> usize;
}

/// An owned Core Foundation reference, released on drop.
struct Owned(CfRef);

impl Owned {
    fn new(reference: CfRef) -> Option<Self> {
        (!reference.is_null()).then_some(Self(reference))
    }

    fn get(&self) -> CfRef {
        self.0
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by a Create or Copy function and is released exactly once.
        unsafe { CFRelease(self.0) }
    }
}

fn unsupported() -> DecodeError {
    DecodeError::Unsupported("macOS cannot read this image".to_string())
}

fn failed(message: &str) -> DecodeError {
    DecodeError::Failed(message.to_string())
}

fn create_string(text: &str) -> Result<Owned, DecodeError> {
    let length = CfIndex::try_from(text.len()).map_err(|_| failed("type name too long"))?;
    // SAFETY: the pointer and length describe the live `text` slice; CFString copies the bytes.
    Owned::new(unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            text.as_ptr(),
            length,
            CF_STRING_ENCODING_UTF8,
            0,
        )
    })
    .ok_or_else(|| failed("could not create a type name"))
}

fn create_i32(value: i32) -> Result<Owned, DecodeError> {
    // SAFETY: `value` is a live i32 for the call; CFNumber copies it.
    Owned::new(unsafe {
        CFNumberCreate(
            std::ptr::null(),
            CF_NUMBER_SINT32,
            (&value as *const i32).cast(),
        )
    })
    .ok_or_else(|| failed("could not create a number"))
}

/// Create an ImageIO source over a copy of `bytes`. ImageIO refuses data it cannot read.
fn open(bytes: &[u8]) -> Result<Owned, DecodeError> {
    let length = CfIndex::try_from(bytes.len()).map_err(|_| failed("the file is too large"))?;
    // SAFETY: the pointer and length describe the live `bytes` slice; CFData copies them.
    let data = Owned::new(unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), length) })
        .ok_or_else(|| failed("could not read the file into memory"))?;
    // SAFETY: `data` is a live CFData. The source retains it, so `data` may drop after this call.
    let source = Owned::new(unsafe { CGImageSourceCreateWithData(data.get(), std::ptr::null()) })
        .ok_or_else(unsupported)?;
    // SAFETY: `source` is a live CGImageSource.
    if unsafe { CGImageSourceGetCount(source.get()) } == 0 {
        return Err(unsupported());
    }
    Ok(source)
}

fn dimension(dictionary: CfRef, key: CfRef) -> Result<u32, DecodeError> {
    // SAFETY: `dictionary` is a live CFDictionary and `key` a valid CFString key. The result is a
    // Get-rule reference owned by the dictionary, so it is not released here.
    let number = unsafe { CFDictionaryGetValue(dictionary, key) };
    if number.is_null() {
        return Err(unsupported());
    }
    let mut value: i64 = 0;
    // SAFETY: `number` is a CFNumber; `value` is a live i64 that CFNumberGetValue writes as SInt64.
    let converted =
        unsafe { CFNumberGetValue(number, CF_NUMBER_SINT64, (&mut value as *mut i64).cast()) };
    if converted == 0 {
        return Err(unsupported());
    }
    u32::try_from(value)
        .ok()
        .filter(|v| *v > 0)
        .ok_or_else(unsupported)
}

/// Read the header's pixel size without decoding pixels.
pub(crate) fn probe(bytes: &[u8]) -> Result<ImageSize, DecodeError> {
    let source = open(bytes)?;
    // SAFETY: `source` is a live CGImageSource; index 0 exists because `open` checked the count.
    let properties = Owned::new(unsafe {
        CGImageSourceCopyPropertiesAtIndex(source.get(), 0, std::ptr::null())
    })
    .ok_or_else(unsupported)?;
    // SAFETY: the ImageIO property keys are process-lifetime constants.
    let (width_key, height_key) =
        unsafe { (kCGImagePropertyPixelWidth, kCGImagePropertyPixelHeight) };
    Ok(ImageSize {
        width: dimension(properties.get(), width_key)?,
        height: dimension(properties.get(), height_key)?,
    })
}

/// Decode the first image at a longest edge of `max_edge` and encode it as PNG.
pub(crate) fn decode(bytes: &[u8], max_edge: u32) -> Result<(ImageSize, Vec<u8>), DecodeError> {
    let source = open(bytes)?;
    let edge = i32::try_from(max_edge).map_err(|_| failed("the requested size is too large"))?;
    let edge_number = create_i32(edge)?;
    // SAFETY: the ImageIO and CoreFoundation constants are process-lifetime values.
    let (keys, values) = unsafe {
        (
            [
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            ],
            [kCFBooleanTrue, kCFBooleanTrue, edge_number.get()],
        )
    };
    // SAFETY: both arrays hold three live references; the callback structs are CoreFoundation's own
    // type-callback tables, whose addresses are all that CFDictionaryCreate reads.
    let options = Owned::new(unsafe {
        CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            3,
            std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks).cast(),
            std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks).cast(),
        )
    })
    .ok_or_else(|| failed("could not set up the decoder"))?;
    // SAFETY: `source` is live and index 0 exists; `options` is a live CFDictionary.
    let image =
        Owned::new(unsafe { CGImageSourceCreateThumbnailAtIndex(source.get(), 0, options.get()) })
            .ok_or_else(|| failed("the system decoder could not decode this image"))?;
    // SAFETY: `image` is a live CGImage.
    let (width, height) = unsafe { (CGImageGetWidth(image.get()), CGImageGetHeight(image.get())) };
    let size = ImageSize {
        width: u32::try_from(width).map_err(|_| failed("decoded width is out of range"))?,
        height: u32::try_from(height).map_err(|_| failed("decoded height is out of range"))?,
    };
    let out = Owned::new(unsafe { CFDataCreateMutable(std::ptr::null(), 0) })
        .ok_or_else(|| failed("could not allocate the PNG buffer"))?;
    let png_type = create_string("public.png")?;
    // SAFETY: `out` and `png_type` are live; the destination retains `out` for its lifetime.
    let destination = Owned::new(unsafe {
        CGImageDestinationCreateWithData(out.get(), png_type.get(), 1, std::ptr::null())
    })
    .ok_or_else(|| failed("could not start the PNG encoder"))?;
    // SAFETY: `destination` and `image` are live.
    unsafe { CGImageDestinationAddImage(destination.get(), image.get(), std::ptr::null()) };
    // SAFETY: `destination` is live; it writes into `out` when finalized.
    if unsafe { CGImageDestinationFinalize(destination.get()) } == 0 {
        return Err(failed("the PNG encoder failed"));
    }
    let png = copy_data(out.get())?;
    Ok((size, png))
}

/// Copy the bytes of a CFData, refusing a buffer larger than the output limit.
fn copy_data(data: CfRef) -> Result<Vec<u8>, DecodeError> {
    // SAFETY: `data` is a live CFData.
    let length = usize::try_from(unsafe { CFDataGetLength(data) })
        .map_err(|_| failed("the PNG is empty"))?;
    if length == 0 {
        return Err(failed("the PNG is empty"));
    }
    if length > MAX_OUTPUT_BYTES {
        return Err(DecodeError::TooLarge(
            "the decoded picture is too large to show at this size".to_string(),
        ));
    }
    // SAFETY: `data` is live and holds `length` readable bytes; the copy ends before `data` drops.
    let pointer = unsafe { CFDataGetBytePtr(data) };
    if pointer.is_null() {
        return Err(failed("the PNG buffer is unreadable"));
    }
    // SAFETY: as above: `pointer` addresses `length` initialized bytes owned by `data`.
    Ok(unsafe { std::slice::from_raw_parts(pointer, length) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::{decode, probe};

    /// A one-pixel grey TIFF: header, nine directory entries, then the pixel.
    fn tiny_tiff() -> Vec<u8> {
        let mut file = vec![b'I', b'I', 42, 0, 8, 0, 0, 0, 9, 0];
        for (tag, value) in [
            (256u16, 1u32),
            (257, 1),
            (258, 8),
            (259, 1),
            (262, 1),
            (273, 122),
            (277, 1),
            (278, 1),
            (279, 1),
        ] {
            file.extend(tag.to_le_bytes());
            file.extend(4u16.to_le_bytes());
            file.extend(1u32.to_le_bytes());
            file.extend(value.to_le_bytes());
        }
        file.extend([0, 0, 0, 0, 128]);
        file
    }

    #[test]
    fn a_tiff_decodes_to_png_through_the_system() {
        let tiff = tiny_tiff();
        let size = probe(&tiff).expect("size");
        assert_eq!((size.width, size.height), (1, 1));
        let (size, png) = decode(&tiff, 64).expect("decode");
        assert_eq!((size.width, size.height), (1, 1));
        assert!(png.starts_with(b"\x89PNG"));
    }
}
