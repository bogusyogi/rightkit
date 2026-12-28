//! The hardware H.264 encoder transform, driven through its asynchronous events.

use std::mem::ManuallyDrop;

use ::windows::core::{Interface, GUID};
use ::windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_Base, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount,
    CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode,
    ICodecAPI, IMFActivate, IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFTransform,
    METransformHaveOutput, METransformNeedInput, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Video, MFNominalRange_16_235, MFTEnumEx, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoTransferMatrix_BT709,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MF_EVENT_FLAG_NO_WAIT, MF_E_NO_EVENTS_AVAILABLE,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_AVG_BITRATE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_YUV_MATRIX, MF_TRANSFORM_ASYNC_UNLOCK,
};
use ::windows::Win32::System::Com::CoTaskMemFree;
use ::windows::Win32::System::Variant::VARIANT;

use super::failed;
use crate::{annexb, Error};

/// One encoded picture.
pub struct Unit {
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub timestamp_us: u64,
}

pub struct Encoder {
    activate: IMFActivate,
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    codec: ICodecAPI,
    wanted: u32,
    fps: u32,
}

impl Encoder {
    /// The first hardware encoder that accepts the format. `width` and `height` are even.
    pub fn start(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Result<Self, Error> {
        for activate in hardware()? {
            match Self::configure(&activate, width, height, fps, bitrate_bps) {
                Ok(encoder) => return Ok(encoder),
                Err(_) => {
                    let _ = unsafe { activate.ShutdownObject() };
                }
            }
        }
        Err(Error::NoHardwareEncoder)
    }

    fn configure(
        activate: &IMFActivate,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
    ) -> Result<Self, Error> {
        let transform: IMFTransform =
            unsafe { activate.ActivateObject() }.map_err(failed("activate encoder"))?;
        let attributes =
            unsafe { transform.GetAttributes() }.map_err(failed("encoder attributes"))?;
        unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }
            .map_err(failed("unlock encoder"))?;
        let events: IMFMediaEventGenerator = transform.cast().map_err(failed("encoder events"))?;
        let codec: ICodecAPI = transform.cast().map_err(failed("encoder controls"))?;

        set(
            &codec,
            &CODECAPI_AVEncCommonRateControlMode,
            VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
        )
        .map_err(failed("constant bitrate"))?;
        set(
            &codec,
            &CODECAPI_AVEncCommonMeanBitRate,
            VARIANT::from(bitrate_bps),
        )
        .map_err(failed("bitrate"))?;
        set(&codec, &CODECAPI_AVLowLatencyMode, VARIANT::from(true))
            .map_err(failed("low latency"))?;
        let _ = set(
            &codec,
            &CODECAPI_AVEncMPVDefaultBPictureCount,
            VARIANT::from(0u32),
        );
        let _ = set(&codec, &CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps * 10));

        let output = media_type(MFVideoFormat_H264, width, height, fps)?;
        unsafe {
            output
                .SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps)
                .and_then(|()| {
                    output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)
                })
                .and_then(|()| transform.SetOutputType(0, &output, 0))
        }
        .map_err(failed("encoder output type"))?;
        let input = media_type(MFVideoFormat_NV12, width, height, fps)?;
        unsafe {
            input
                .SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)
                .and_then(|()| {
                    input.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
                })
                .and_then(|()| transform.SetInputType(0, &input, 0))
                .and_then(|()| transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0))
                .and_then(|()| transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0))
        }
        .map_err(failed("encoder input type"))?;
        Ok(Self {
            activate: activate.clone(),
            transform,
            events,
            codec,
            wanted: 0,
            fps,
        })
    }

    pub fn set_bitrate(&self, bitrate_bps: u32) -> Result<(), Error> {
        set(
            &self.codec,
            &CODECAPI_AVEncCommonMeanBitRate,
            VARIANT::from(bitrate_bps),
        )
        .map_err(failed("bitrate"))
    }

    /// Handles every waiting encoder event and returns the pictures that came out.
    pub fn drain(&mut self) -> Result<Vec<Unit>, Error> {
        let mut units = Vec::new();
        loop {
            let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(units),
                Err(e) => return Err(failed("encoder event")(e)),
            };
            let kind = unsafe { event.GetType() }.map_err(failed("encoder event type"))?;
            if kind == METransformNeedInput.0 as u32 {
                self.wanted += 1;
            } else if kind == METransformHaveOutput.0 as u32 {
                units.extend(self.output()?);
            }
        }
    }

    /// Feeds one NV12 picture if the encoder asked for one; `false` when it did not.
    pub fn submit(&mut self, nv12: &[u8], time_us: u64, keyframe: bool) -> Result<bool, Error> {
        if self.wanted == 0 {
            return Ok(false);
        }
        if keyframe {
            set(
                &self.codec,
                &CODECAPI_AVEncVideoForceKeyFrame,
                VARIANT::from(1u32),
            )
            .map_err(failed("force keyframe"))?;
        }
        let sample = sample(nv12.len())?;
        unsafe {
            let buffer = sample.GetBufferByIndex(0).map_err(failed("input buffer"))?;
            let mut data = std::ptr::null_mut();
            buffer
                .Lock(&mut data, None, None)
                .map_err(failed("lock input"))?;
            // Safety: the buffer was created with room for `nv12.len()` bytes.
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), data, nv12.len());
            buffer
                .Unlock()
                .and_then(|()| buffer.SetCurrentLength(nv12.len() as u32))
                .and_then(|()| sample.SetSampleTime(time_us as i64 * 10))
                .and_then(|()| sample.SetSampleDuration(10_000_000 / i64::from(self.fps)))
                .and_then(|()| self.transform.ProcessInput(0, &sample, 0))
                .map_err(failed("encode"))?;
        }
        self.wanted -= 1;
        Ok(true)
    }

    fn output(&mut self) -> Result<Option<Unit>, Error> {
        let info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(failed("output"))?;
        let provided = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        let own = if provided {
            None
        } else {
            Some(sample(info.cbSize as usize)?)
        };
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(own),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0;
        let result = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
        // Safety: each field is taken exactly once and dropped here.
        let (sample, _events) = unsafe {
            (
                ManuallyDrop::take(&mut buffers[0].pSample),
                ManuallyDrop::take(&mut buffers[0].pEvents),
            )
        };
        match result {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                unsafe {
                    self.transform
                        .GetOutputAvailableType(0, 0)
                        .and_then(|t| self.transform.SetOutputType(0, &t, 0))
                }
                .map_err(failed("output type change"))?;
                return Ok(None);
            }
            Err(e) => return Err(failed("encoder output")(e)),
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        let bytes = unsafe { contents(&sample) }?;
        let (data, keyframe) = annexb::access_unit(&bytes, &self.parameter_sets())
            .ok_or_else(|| Error::Failed("the encoder's output is not H.264".into()))?;
        let time = unsafe { sample.GetSampleTime() }.unwrap_or(0);
        Ok(Some(Unit {
            data,
            keyframe,
            timestamp_us: time.max(0) as u64 / 10,
        }))
    }

    fn parameter_sets(&self) -> Vec<u8> {
        unsafe {
            let Ok(current) = self.transform.GetOutputCurrentType(0) else {
                return Vec::new();
            };
            let Ok(len) = current.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else {
                return Vec::new();
            };
            let mut blob = vec![0; len as usize];
            match current.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None) {
                Ok(()) => blob,
                Err(_) => Vec::new(),
            }
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}

unsafe fn contents(sample: &IMFSample) -> Result<Vec<u8>, Error> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(failed("output buffer"))?;
    let mut data = std::ptr::null_mut();
    let mut len = 0;
    unsafe { buffer.Lock(&mut data, None, Some(&mut len)) }.map_err(failed("lock output"))?;
    // Safety: Lock returned `len` readable bytes, valid until Unlock.
    let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) }.to_vec();
    unsafe { buffer.Unlock() }.map_err(failed("unlock output"))?;
    Ok(bytes)
}

fn sample(len: usize) -> Result<IMFSample, Error> {
    unsafe {
        let sample = MFCreateSample().map_err(failed("sample"))?;
        let buffer = MFCreateMemoryBuffer(len as u32).map_err(failed("buffer"))?;
        sample.AddBuffer(&buffer).map_err(failed("add buffer"))?;
        Ok(sample)
    }
}

fn set(codec: &ICodecAPI, key: &GUID, value: VARIANT) -> ::windows::core::Result<()> {
    unsafe { codec.SetValue(key, &value) }
}

fn media_type(subtype: GUID, width: u32, height: u32, fps: u32) -> Result<IMFMediaType, Error> {
    let pair = |a: u32, b: u32| (u64::from(a) << 32) | u64::from(b);
    unsafe {
        let media = MFCreateMediaType().map_err(failed("media type"))?;
        media
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|()| media.SetGUID(&MF_MT_SUBTYPE, &subtype))
            .and_then(|()| media.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height)))
            .and_then(|()| media.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1)))
            .and_then(|()| {
                media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            })
            .map_err(failed("media type"))?;
        Ok(media)
    }
}

/// The hardware H.264 encoders taking NV12, best first.
fn hardware() -> Result<Vec<IMFActivate>, Error> {
    let info = |subtype| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    let (input, output) = (info(MFVideoFormat_NV12), info(MFVideoFormat_H264));
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0;
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut list,
            &mut count,
        )
    }
    .map_err(failed("MFTEnumEx"))?;
    if list.is_null() {
        return Ok(Vec::new());
    }
    // Safety: MFTEnumEx returned `count` slots in a CoTaskMem block; each is taken once, then the block is freed.
    let found = unsafe { std::slice::from_raw_parts_mut(list, count as usize) }
        .iter_mut()
        .filter_map(Option::take)
        .collect();
    unsafe { CoTaskMemFree(Some(list as *const _)) };
    Ok(found)
}
