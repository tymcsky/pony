//! Gets what Windows puts on the screen for a window (Windows Graphics Capture).

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use windows::{
    Graphics::{
        Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{E_FAIL, HMODULE, HWND},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::IDXGIDevice,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
    },
    core::{Interface, Result, factory},
};

use super::picture_of;
use crate::Picture;

/// How long the first picture may take.
const FIRST: Duration = Duration::from_secs(1);
/// The first one can still be an old one, so this waits for others.
const NEWER: Duration = Duration::from_millis(150);
const PAUSE: Duration = Duration::from_millis(10);

struct Card {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

pub fn capture(window: HWND) -> Result<Picture> {
    let card = Card::open()?;
    // SAFETY: this takes any window.
    let item: GraphicsCaptureItem = unsafe {
        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(window)?
    };
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &card.for_windows()?,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        item.Size()?,
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    // Older versions of Windows cannot leave these out. The picture is as good with them.
    let _ = session.SetIsCursorCaptureEnabled(false);
    let _ = session.SetIsBorderRequired(false);
    let picture = session
        .StartCapture()
        .and_then(|()| card.read(&newest(&pool)?));
    // Nothing depends on these: what is not closed ends when it is dropped.
    let _ = session.Close();
    let _ = pool.Close();
    picture
}

fn newest(pool: &Direct3D11CaptureFramePool) -> Result<Direct3D11CaptureFrame> {
    let started = Instant::now();
    let (mut found, mut until) = (None, started + FIRST);
    while Instant::now() < until {
        // There is an error instead of a frame if none has come yet.
        if let Ok(frame) = pool.TryGetNextFrame() {
            if found.is_none() {
                until = Instant::now() + NEWER;
            }
            found = Some(frame);
        }
        sleep(PAUSE);
    }
    found.ok_or_else(|| E_FAIL.into())
}

impl Card {
    fn open() -> Result<Self> {
        // A computer without a graphics card has one in software.
        Self::of(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Self::of(D3D_DRIVER_TYPE_WARP))
    }

    fn of(kind: D3D_DRIVER_TYPE) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: both can be written to until the call returns.
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        match (device, context) {
            (Some(device), Some(context)) => Ok(Card { device, context }),
            _ => Err(E_FAIL.into()),
        }
    }

    fn for_windows(&self) -> Result<IDirect3DDevice> {
        let device: IDXGIDevice = self.device.cast()?;
        // SAFETY: the device lives until the call returns, and the answer keeps what it needs.
        unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device) }?.cast()
    }

    /// Copies a frame from the graphics card.
    fn read(&self, frame: &Direct3D11CaptureFrame) -> Result<Picture> {
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the textures belong to this device and live until the end. The memory is only read
        // while it is mapped, and each row has `RowPitch` bytes.
        unsafe {
            let texture: ID3D11Texture2D = access.GetInterface()?;
            let mut about = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut about);
            about.Usage = D3D11_USAGE_STAGING;
            about.BindFlags = 0;
            about.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            about.MiscFlags = 0;
            let mut copy = None;
            self.device.CreateTexture2D(&about, None, Some(&mut copy))?;
            let copy = copy.ok_or(E_FAIL)?;
            self.context.CopyResource(&copy, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let (width, height) = (about.Width as usize, about.Height as usize);
            let mut pixels = Vec::with_capacity(width * height * 4);
            for row in 0..height {
                let start = mapped
                    .pData
                    .cast::<u8>()
                    .add(row * mapped.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(start, width * 4));
            }
            self.context.Unmap(&copy, 0);
            Ok(picture_of(width, height, &pixels))
        }
    }
}
