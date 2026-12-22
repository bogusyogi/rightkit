//! Windows system decoder: the Windows Imaging Component (WIC). It reads TIFF on every Windows
//! install. HEIC needs the user's HEVC/HEIF codec; when the codec is missing WIC refuses the file and
//! the error is reported as unsupported, with the codec named in plain words.
//!
//! Lifetime: `IWICStream::InitializeFromMemory` borrows the buffer instead of copying it, so the
//! decoder, the frames and the stream all stay inside the functions below, which own `bytes`.

use windows::core::{Error, IUnknown, Interface};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapDecoder, IWICBitmapFrameEncode, IWICImagingFactory, IWICPalette,
    WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, IPropertyBag2};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IStream, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, STREAM_SEEK_END, STREAM_SEEK_SET,
};

use crate::image_decode::{fit_within, DecodeError, ImageSize, MAX_OUTPUT_BYTES};

const HEIC_HINT: &str = "Windows cannot decode this image. HEIC needs the HEIF Image Extensions from the Microsoft Store";

fn failed(error: Error) -> DecodeError {
    DecodeError::Failed(format!("Windows could not decode this image: {error}"))
}

fn unsupported(error: Error) -> DecodeError {
    DecodeError::Unsupported(format!("{HEIC_HINT} ({error})"))
}

/// Initialises COM on this thread for the guard's lifetime. When the thread already has COM with
/// another apartment mode, the guard does nothing and COM calls use the existing state.
struct ComScope {
    initialised: bool,
}

impl ComScope {
    fn enter() -> Self {
        // SAFETY: plain COM initialisation on the current thread, balanced by `Drop` below.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            initialised: hr.is_ok(),
        }
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.initialised {
            // SAFETY: balances the successful `CoInitializeEx` in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Create the WIC factory. Must run inside a [`ComScope`].
unsafe fn factory() -> Result<IWICImagingFactory, DecodeError> {
    // SAFETY: the CLSID is a WIC constant; no outer aggregate is used.
    unsafe {
        CoCreateInstance(
            &CLSID_WICImagingFactory,
            None::<&IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(failed)
}

/// Open a WIC decoder over `bytes`. A missing codec or an unknown container is reported as
/// unsupported so the viewer can name the codec.
unsafe fn open_decoder(
    factory: &IWICImagingFactory,
    bytes: &[u8],
) -> Result<IWICBitmapDecoder, DecodeError> {
    // SAFETY: `bytes` outlives the stream, decoder and frames because every caller keeps them in
    // one function scope (see the module note).
    unsafe {
        let stream = factory.CreateStream().map_err(failed)?;
        stream.InitializeFromMemory(bytes).map_err(failed)?;
        let istream: IStream = stream.cast().map_err(failed)?;
        factory
            .CreateDecoderFromStream(&istream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(unsupported)
    }
}

/// Read the header's pixel size without decoding pixels.
pub(crate) fn probe(bytes: &[u8]) -> Result<ImageSize, DecodeError> {
    let _com = ComScope::enter();
    // SAFETY: COM is initialised on this thread for `_com`'s lifetime; every interface is released
    // on drop and `bytes` outlives the decoder.
    unsafe {
        let factory = factory()?;
        let decoder = open_decoder(&factory, bytes)?;
        let frame = decoder.GetFrame(0).map_err(failed)?;
        let (mut width, mut height) = (0u32, 0u32);
        frame.GetSize(&mut width, &mut height).map_err(failed)?;
        Ok(ImageSize { width, height })
    }
}

/// Decode the first frame at a longest edge of `max_edge` and encode it as PNG.
pub(crate) fn decode(bytes: &[u8], max_edge: u32) -> Result<(ImageSize, Vec<u8>), DecodeError> {
    let _com = ComScope::enter();
    // SAFETY: as in `probe`; the stream, converter, scaler and encoder objects are all dropped
    // before `bytes` and the COM guard go out of scope.
    unsafe {
        let factory = factory()?;
        let decoder = open_decoder(&factory, bytes)?;
        let frame = decoder.GetFrame(0).map_err(failed)?;
        let (mut width, mut height) = (0u32, 0u32);
        frame.GetSize(&mut width, &mut height).map_err(failed)?;
        let (out_width, out_height) = fit_within(width, height, max_edge);

        // 32bpp BGRA is the pixel layout the PNG encoder accepts for every source format.
        let converter = factory.CreateFormatConverter().map_err(failed)?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(failed)?;
        let scaler = factory.CreateBitmapScaler().map_err(failed)?;
        scaler
            .Initialize(
                &converter,
                out_width,
                out_height,
                WICBitmapInterpolationModeFant,
            )
            .map_err(failed)?;

        let out = CreateStreamOnHGlobal(HGLOBAL(std::ptr::null_mut()), true).map_err(failed)?;
        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .map_err(failed)?;
        encoder
            .Initialize(&out, WICBitmapEncoderNoCache)
            .map_err(failed)?;
        let mut frame_out: Option<IWICBitmapFrameEncode> = None;
        encoder
            .CreateNewFrame(&mut frame_out, std::ptr::null_mut())
            .map_err(failed)?;
        let frame_out = frame_out.ok_or_else(|| {
            DecodeError::Failed("Windows could not start the PNG encoder".to_string())
        })?;
        frame_out
            .Initialize(None::<&IPropertyBag2>)
            .map_err(failed)?;
        frame_out
            .WriteSource(&scaler, std::ptr::null())
            .map_err(failed)?;
        frame_out.Commit().map_err(failed)?;
        encoder.Commit().map_err(failed)?;

        let png = read_stream(&out)?;
        Ok((
            ImageSize {
                width: out_width,
                height: out_height,
            },
            png,
        ))
    }
}

/// Copy everything written to an in-memory stream, refusing anything above the output limit.
unsafe fn read_stream(stream: &IStream) -> Result<Vec<u8>, DecodeError> {
    let mut end = 0u64;
    // SAFETY: `end` is a live u64 that Seek writes through the raw pointer.
    unsafe {
        stream
            .Seek(0, STREAM_SEEK_END, Some(&mut end as *mut u64))
            .map_err(failed)?;
        stream.Seek(0, STREAM_SEEK_SET, None).map_err(failed)?;
    }
    let length = usize::try_from(end)
        .ok()
        .filter(|len| *len > 0)
        .ok_or_else(|| DecodeError::Failed("the PNG encoder wrote nothing".to_string()))?;
    if length > MAX_OUTPUT_BYTES {
        return Err(DecodeError::TooLarge(
            "the decoded picture is too large to show at this size".to_string(),
        ));
    }
    let mut buffer = vec![0u8; length];
    let mut filled = 0usize;
    while filled < length {
        let want = u32::try_from(length - filled).unwrap_or(u32::MAX);
        let mut got = 0u32;
        // SAFETY: the pointer addresses `want` writable bytes at `buffer[filled..]`, and `got` is a
        // live u32 that Read writes through the raw pointer.
        unsafe {
            stream
                .Read(
                    buffer[filled..].as_mut_ptr().cast(),
                    want,
                    Some(&mut got as *mut u32),
                )
                .ok()
                .map_err(failed)?;
        }
        if got == 0 {
            return Err(DecodeError::Failed(
                "Windows ended the PNG early".to_string(),
            ));
        }
        filled += usize::try_from(got).unwrap_or(0);
    }
    Ok(buffer)
}
