//! AVIF and HEIC through Windows Imaging Component, the decoders Windows itself
//! uses for Photos and Explorer thumbnails.
//!
//! Windows decodes them once Microsoft's free codec extensions are installed
//! from the Microsoft Store: "HEIF Image Extensions" for both, plus
//! "AV1 Video Extension" for AVIF and "HEVC Video Extensions" for HEIC. Nothing
//! is bundled with PandEH, and HEVC's patent licensing stays with the codec
//! Microsoft ships.

use crate::decode::Rgba;
use crate::formats::{Format, PageDecoder};
use anyhow::{bail, Result};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, WINCODEC_ERR_COMPONENTNOTFOUND};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

pub struct Wic;

impl PageDecoder for Wic {
    fn name(&self) -> &'static str {
        "Windows Imaging Component"
    }
    fn handles(&self, format: Format) -> bool {
        matches!(format, Format::Avif | Format::Heic)
    }
    fn decode(&self, bytes: &[u8], format: Format) -> Result<Rgba> {
        let _com = Com::enter();
        match decode(bytes) {
            Ok(img) => Ok(img),
            Err(e) if e.code() == WINCODEC_ERR_COMPONENTNOTFOUND => {
                bail!("{}", missing_codec(format))
            }
            Err(e) => bail!(
                "Windows could not decode this {} image: {}",
                format.name(),
                e.message()
            ),
        }
    }
}

/// What to install when Windows has no decoder for `format`.
pub fn missing_codec(format: Format) -> String {
    let video = if format == Format::Avif {
        "AV1 Video Extension"
    } else {
        "HEVC Video Extensions"
    };
    format!(
        "{} images need Microsoft's \"HEIF Image Extensions\" and \"{video}\" from the Microsoft Store",
        format.name()
    )
}

fn decode(bytes: &[u8]) -> windows::core::Result<Rgba> {
    // SAFETY: plain COM calls on interfaces this function owns; `bytes` outlives
    // the stream that reads it, and the pixel buffer is exactly stride * height.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let rgba = factory.CreateFormatConverter()?;
        rgba.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut w, mut h) = (0u32, 0u32);
        rgba.GetSize(&mut w, &mut h)?;
        if crate::formats::check_pixels(w.into(), h.into()).is_err() {
            return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
        }
        let mut data = vec![0u8; w as usize * h as usize * 4];
        rgba.CopyPixels(std::ptr::null(), w * 4, &mut data)?;
        Ok(Rgba { w, h, data })
    }
}

/// COM switched on for this thread for the length of one decode, and switched
/// off again only if this call was the one that switched it on.
struct Com(bool);

impl Com {
    fn enter() -> Com {
        // SAFETY: CoInitializeEx is callable on any thread. A thread already in
        // single-threaded mode answers RPC_E_CHANGED_MODE, and WIC works there too.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com(hr.is_ok() && hr != RPC_E_CHANGED_MODE)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}
