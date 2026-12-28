//! Windows.Graphics.Capture of one monitor, read back as NV12.

use ::windows::core::{factory, Interface};
use ::windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use ::windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use ::windows::Graphics::DirectX::DirectXPixelFormat;
use ::windows::Win32::Foundation::HMODULE;
use ::windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use ::windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use ::windows::Win32::Graphics::Dxgi::IDXGIDevice;
use ::windows::Win32::Graphics::Gdi::HMONITOR;
use ::windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use ::windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

use super::failed;
use crate::{nv12, Error};

pub struct Capture {
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: (u32, u32),
}

impl Capture {
    pub fn start(monitor: HMONITOR) -> Result<Self, Error> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(failed("capture item interop"))?;
        let item: GraphicsCaptureItem =
            unsafe { interop.CreateForMonitor(monitor) }.map_err(failed("CreateForMonitor"))?;
        let size = item.Size().map_err(failed("capture item size"))?;
        if size.Width < 2 || size.Height < 2 {
            return Err(Error::Failed("the monitor reported an empty size".into()));
        }
        let (width, height) = (size.Width as u32, size.Height as u32);

        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(failed("D3D11CreateDevice"))?;
        let (Some(device), Some(context)) = (device, context) else {
            return Err(Error::Failed("D3D11CreateDevice returned nothing".into()));
        };
        let dxgi: IDXGIDevice = device.cast().map_err(failed("IDXGIDevice"))?;
        let winrt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .and_then(|inspectable| inspectable.cast())
            .map_err(failed("IDirect3DDevice"))?;

        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }
            .map_err(failed("staging texture"))?;
        let staging = staging.ok_or_else(|| Error::Failed("no staging texture".into()))?;

        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )
        .map_err(failed("frame pool"))?;
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(failed("capture session"))?;
        session
            .SetIsCursorCaptureEnabled(true)
            .map_err(failed("cursor capture"))?;
        session.StartCapture().map_err(failed("StartCapture"))?;
        Ok(Self {
            context,
            staging,
            pool,
            session,
            size: (width, height),
        })
    }

    /// The encoded size: the monitor's, rounded down to even.
    pub fn picture(&self) -> (u32, u32) {
        (self.size.0 & !1, self.size.1 & !1)
    }

    /// Converts the newest waiting frame into `out`. `false` when nothing new of the expected size is waiting.
    pub fn grab(&self, out: &mut [u8]) -> Result<bool, Error> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(older) = newest.replace(frame) {
                let _ = older.Close();
            }
        }
        let Some(frame) = newest else {
            return Ok(false);
        };
        let texture: ID3D11Texture2D = frame
            .Surface()
            .and_then(|surface| surface.cast::<IDirect3DDxgiInterfaceAccess>())
            .and_then(|access| unsafe { access.GetInterface() })
            .map_err(failed("frame surface"))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        if (desc.Width, desc.Height) != self.size {
            let _ = frame.Close();
            return Ok(false);
        }
        unsafe { self.context.CopyResource(&self.staging, &texture) };
        let _ = frame.Close();

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(failed("map frame"))?;
        let stride = mapped.RowPitch as usize;
        let (width, height) = self.picture();
        let rows = self.size.1 as usize;
        // Safety: the mapped staging texture holds `rows` rows of `stride` bytes, the last at least one row wide.
        let pixels = unsafe {
            std::slice::from_raw_parts(
                mapped.pData as *const u8,
                stride * (rows - 1) + self.size.0 as usize * 4,
            )
        };
        let converted = nv12::from_bgra(pixels, stride, width as usize, height as usize, out);
        unsafe { self.context.Unmap(&self.staging, 0) };
        Ok(converted)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
