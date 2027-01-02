//! Image formats: detection from the file's first bytes, a registry of
//! decoders (so more can be added), and tolerant decoding that recovers what
//! it can from truncated or damaged files.

use crate::decode::Rgba;
use anyhow::{anyhow, bail, Result};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Jpeg,
    Png,
    Gif,
    WebP,
    Bmp,
    Tiff,
    Tga,
    Ico,
    Avif,
    Heic,
    Jxl,
    Psd,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Jpeg => "JPEG",
            Format::Png => "PNG",
            Format::Gif => "GIF",
            Format::WebP => "WebP",
            Format::Bmp => "BMP",
            Format::Tiff => "TIFF",
            Format::Tga => "TGA",
            Format::Ico => "ICO",
            Format::Avif => "AVIF",
            Format::Heic => "HEIC",
            Format::Jxl => "JPEG XL",
            Format::Psd => "PSD",
        }
    }

    /// File extensions that are correct for this format; the first is the preferred one.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Format::Jpeg => &["jpg", "jpeg", "jpe", "jfif"],
            Format::Png => &["png"],
            Format::Gif => &["gif"],
            Format::WebP => &["webp"],
            Format::Bmp => &["bmp"],
            Format::Tiff => &["tif", "tiff"],
            Format::Tga => &["tga"],
            Format::Ico => &["ico"],
            Format::Avif => &["avif"],
            Format::Heic => &["heic", "heif"],
            Format::Jxl => &["jxl"],
            Format::Psd => &["psd"],
        }
    }

    fn image_crate(self) -> Option<image::ImageFormat> {
        Some(match self {
            Format::Jpeg => image::ImageFormat::Jpeg,
            Format::Png => image::ImageFormat::Png,
            Format::Gif => image::ImageFormat::Gif,
            Format::WebP => image::ImageFormat::WebP,
            Format::Bmp => image::ImageFormat::Bmp,
            Format::Tiff => image::ImageFormat::Tiff,
            Format::Tga => image::ImageFormat::Tga,
            Format::Ico => image::ImageFormat::Ico,
            _ => return None,
        })
    }
}

/// Detect the format from the content. The extension is never consulted.
pub fn sniff(b: &[u8]) -> Option<Format> {
    let at = |off: usize, magic: &[u8]| {
        b.len() >= off + magic.len() && &b[off..off + magic.len()] == magic
    };
    if at(0, &[0xFF, 0xD8, 0xFF]) {
        Some(Format::Jpeg)
    } else if at(0, &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(Format::Png)
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        Some(Format::Gif)
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Some(Format::WebP)
    } else if at(0, b"BM") && b.len() > 14 {
        Some(Format::Bmp)
    } else if at(0, b"II*\0") || at(0, b"MM\0*") {
        Some(Format::Tiff)
    } else if at(0, &[0xFF, 0x0A])
        || at(
            0,
            &[
                0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
            ],
        )
    {
        Some(Format::Jxl)
    } else if at(0, b"8BPS") {
        Some(Format::Psd)
    } else if at(4, b"ftyp") && b.len() >= 12 {
        match &b[8..12] {
            b"avif" | b"avis" => Some(Format::Avif),
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"heim" | b"heis" => {
                Some(Format::Heic)
            }
            _ => None,
        }
    } else if at(0, &[0, 0, 1, 0]) {
        Some(Format::Ico)
    } else {
        None
    }
}

/// True when `name`'s extension does not match what the content really is.
pub fn wrong_extension(name: &str, actual: Format) -> bool {
    match name.rsplit_once('.') {
        Some((_, ext)) => !actual
            .extensions()
            .contains(&ext.to_ascii_lowercase().as_str()),
        None => true,
    }
}

/// A decoder plug-in. Add one to [`decoders`] to support another format.
pub trait PageDecoder: Send + Sync {
    fn name(&self) -> &'static str;
    fn handles(&self, format: Format) -> bool;
    fn decode(&self, bytes: &[u8], format: Format) -> Result<Rgba>;
}

struct ImageCrate;

impl PageDecoder for ImageCrate {
    fn name(&self) -> &'static str {
        "image"
    }
    fn handles(&self, format: Format) -> bool {
        format.image_crate().is_some()
    }
    fn decode(&self, bytes: &[u8], format: Format) -> Result<Rgba> {
        // libwebp decodes a WebP about twice as fast as the pure-Rust decoder; if it cannot, that one tries.
        if format == Format::WebP {
            if let Ok(img) = crate::decode::decode_webp(bytes) {
                return Ok(img);
            }
        }
        let img = image::load_from_memory_with_format(bytes, format.image_crate().unwrap())?;
        let rgba = img.into_rgba8();
        Ok(Rgba {
            w: rgba.width(),
            h: rgba.height(),
            data: rgba.into_raw(),
        })
    }
}

struct JpegXl;

impl PageDecoder for JpegXl {
    fn name(&self) -> &'static str {
        "jxl-oxide"
    }
    fn handles(&self, format: Format) -> bool {
        format == Format::Jxl
    }
    fn decode(&self, bytes: &[u8], _: Format) -> Result<Rgba> {
        let image = jxl_oxide::JxlImage::builder()
            .read(bytes)
            .map_err(|e| anyhow!("{e}"))?;
        check_pixels(image.width().into(), image.height().into())?;
        let render = image.render_frame(0).map_err(|e| anyhow!("{e}"))?;
        let fb = render.image_all_channels();
        let (w, h, ch) = (fb.width(), fb.height(), fb.channels());
        let buf = fb.buf();
        let mut data = Vec::with_capacity(w * h * 4);
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        for px in buf.chunks_exact(ch) {
            let (r, g, b, a) = match ch {
                1 => (px[0], px[0], px[0], 1.0),
                2 => (px[0], px[0], px[0], px[1]),
                3 => (px[0], px[1], px[2], 1.0),
                _ => (px[0], px[1], px[2], px[3]),
            };
            data.extend_from_slice(&[to8(r), to8(g), to8(b), to8(a)]);
        }
        Ok(Rgba {
            w: w as u32,
            h: h as u32,
            data,
        })
    }
}

struct Photoshop;

impl PageDecoder for Photoshop {
    fn name(&self) -> &'static str {
        "psd"
    }
    fn handles(&self, format: Format) -> bool {
        format == Format::Psd
    }
    fn decode(&self, bytes: &[u8], _: Format) -> Result<Rgba> {
        // Its size, from the header (height, then width).
        let at = |i: usize| -> Result<u64> {
            let b = bytes.get(i..i + 4).ok_or_else(|| anyhow!("cut short"))?;
            Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]).into())
        };
        check_pixels(at(18)?, at(14)?)?;
        // Flattened composite, as the file would look when opened.
        let psd = psd::Psd::from_bytes(bytes).map_err(|e| anyhow!("{e}"))?;
        Ok(Rgba {
            w: psd.width(),
            h: psd.height(),
            data: psd.rgba(),
        })
    }
}

/// The installed decoders, tried in order.
pub fn decoders() -> &'static [Box<dyn PageDecoder>] {
    static LIST: OnceLock<Vec<Box<dyn PageDecoder>>> = OnceLock::new();
    LIST.get_or_init(|| {
        #[allow(unused_mut)]
        let mut list: Vec<Box<dyn PageDecoder>> =
            vec![Box::new(ImageCrate), Box::new(JpegXl), Box::new(Photoshop)];
        #[cfg(windows)]
        list.push(Box::new(crate::wic::Wic));
        list
    })
}

pub struct Decoded {
    pub img: Rgba,
    pub format: Format,
    /// Only part of the image could be recovered.
    pub damaged: bool,
}

/// The most pixels a picture may have (1 GB once decoded). A few bytes can claim any size,
/// and the memory for it would be taken before anything shows that they lie.
const MAX_PIXELS: u64 = 256 << 20;

pub(crate) fn check_pixels(w: u64, h: u64) -> Result<()> {
    if w.saturating_mul(h) > MAX_PIXELS {
        bail!("the picture says it is {w} x {h} pixels, which is too large");
    }
    Ok(())
}

/// Run a decoder; one that stops with a program error on a damaged (or hostile) file
/// gives an error like any other, and does not take its thread with it.
pub(crate) fn guarded<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| bail!("the file is damaged in a way its decoder cannot handle"))
}

/// Decode a still image, recovering what is possible from a damaged file.
pub fn decode(bytes: &[u8]) -> Result<Decoded> {
    guarded(|| decode_any(bytes))
}

fn decode_any(bytes: &[u8]) -> Result<Decoded> {
    // TGA has no signature; it is the last resort for unrecognized data.
    let format = sniff(bytes).unwrap_or(Format::Tga);
    let Some(decoder) = decoders().iter().find(|d| d.handles(format)) else {
        bail!("{} images are not supported in this build", format.name());
    };
    match decoder.decode(bytes, format) {
        // The JPEG decoder quietly fills in a cut-off file; a missing end marker gives it away.
        Ok(img) => Ok(Decoded {
            img,
            format,
            damaged: format == Format::Jpeg && !bytes.windows(2).rev().any(|w| w == [0xFF, 0xD9]),
        }),
        Err(e) => match recover(bytes, format) {
            Some(img) => Ok(Decoded {
                img,
                format,
                damaged: true,
            }),
            None if sniff(bytes).is_none() => Err(anyhow!("unrecognized image format")),
            None => Err(e.context(format!("decoding {}", format.name()))),
        },
    }
}

/// A still JPEG or WebP decoded smaller than it is, with the size the file really has.
pub struct Scaled {
    pub img: Rgba,
    pub orig: (u32, u32),
}

/// The pixel size of a still JPEG or WebP, read from its header; `None` for other
/// formats and for animated WebP.
pub fn scalable_size(bytes: &[u8]) -> Option<(u32, u32)> {
    match sniff(bytes)? {
        Format::Jpeg => {
            let mut d = jpeg_decoder::Decoder::new(bytes);
            d.read_info().ok()?;
            let i = d.info()?;
            Some((i.width as u32, i.height as u32))
        }
        Format::WebP => {
            let mut f = std::mem::MaybeUninit::<libwebp_sys::WebPBitstreamFeatures>::uninit();
            // SAFETY: the buffer is valid for its length and `f` is written by the call.
            let f = unsafe {
                if libwebp_sys::WebPGetFeatures(bytes.as_ptr(), bytes.len(), f.as_mut_ptr())
                    != libwebp_sys::VP8StatusCode::VP8_STATUS_OK
                {
                    return None;
                }
                f.assume_init()
            };
            (f.has_animation == 0 && f.width > 0 && f.height > 0)
                .then_some((f.width as u32, f.height as u32))
        }
        _ => None,
    }
}

/// Decode a still JPEG or WebP of `orig` pixels straight to a size that is still at least
/// `target` in both dimensions, which is much faster than decoding it whole. `None` when
/// that would not save anything or does not work (damaged or unusual files): the caller
/// then decodes normally.
pub fn decode_scaled(bytes: &[u8], orig: (u32, u32), target: (u32, u32)) -> Option<Scaled> {
    guarded(|| Ok(scaled(bytes, orig, target))).ok().flatten()
}

fn scaled(bytes: &[u8], orig: (u32, u32), target: (u32, u32)) -> Option<Scaled> {
    check_pixels(orig.0.into(), orig.1.into()).ok()?;
    let img = match sniff(bytes)? {
        Format::Jpeg => decode_jpeg_scaled(bytes, orig, target)?,
        Format::WebP => decode_webp_scaled(bytes, orig, target)?,
        _ => return None,
    };
    (img.w >= target.0 && img.h >= target.1 && (img.w < orig.0 || img.h < orig.1))
        .then_some(Scaled { img, orig })
}

/// JPEG with the decoder's own reduced-size transform: 1/2, 1/4 or 1/8, the smallest
/// that still covers `target`.
fn decode_jpeg_scaled(bytes: &[u8], orig: (u32, u32), target: (u32, u32)) -> Option<Rgba> {
    // A missing end marker means a cut-off file; the normal path recovers what it can.
    if !bytes.windows(2).rev().any(|w| w == [0xFF, 0xD9]) {
        return None;
    }
    let covers = |d: u32| orig.0.div_ceil(d) >= target.0 && orig.1.div_ceil(d) >= target.1;
    let d = [8u32, 4, 2].into_iter().find(|&d| covers(d))?;
    let mut dec = jpeg_decoder::Decoder::new(bytes);
    let (w, h) = dec
        .scale(
            orig.0.div_ceil(d).min(u16::MAX as u32) as u16,
            orig.1.div_ceil(d).min(u16::MAX as u32) as u16,
        )
        .ok()?;
    let raw = dec.decode().ok()?;
    let (w, h) = (w as usize, h as usize);
    let data = match dec.info()?.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 if raw.len() == w * h * 3 => raw
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        jpeg_decoder::PixelFormat::L8 if raw.len() == w * h => {
            raw.iter().flat_map(|&l| [l, l, l, 255]).collect()
        }
        _ => return None,
    };
    Some(Rgba {
        w: w as u32,
        h: h as u32,
        data,
    })
}

/// WebP through libwebp, which can scale while it decodes. Asks for 1.5 times the target
/// (so the final resize with the chosen filter still has something to do), never more
/// than the file's own size.
fn decode_webp_scaled(bytes: &[u8], orig: (u32, u32), target: (u32, u32)) -> Option<Rgba> {
    let s = (target.0 as f64 / orig.0 as f64).max(target.1 as f64 / orig.1 as f64) * 1.5;
    if s >= 1.0 {
        return None;
    }
    let w = ((orig.0 as f64 * s).ceil() as u32)
        .max(target.0)
        .min(orig.0);
    let h = ((orig.1 as f64 * s).ceil() as u32)
        .max(target.1)
        .min(orig.1);
    let mut data = vec![0u8; w as usize * h as usize * 4];
    let mut config = libwebp_sys::WebPDecoderConfig::new().ok()?;
    config.options.use_scaling = 1;
    config.options.scaled_width = w as i32;
    config.options.scaled_height = h as i32;
    config.output.colorspace = libwebp_sys::WEBP_CSP_MODE::MODE_RGBA;
    config.output.is_external_memory = 1;
    config.output.width = w as i32;
    config.output.height = h as i32;
    // SAFETY: the output buffer is ours, w * 4 * h bytes long, and outlives the call; with
    // external memory libwebp writes only there and allocates nothing to free.
    let ok = unsafe {
        config.output.u.RGBA.rgba = data.as_mut_ptr();
        config.output.u.RGBA.stride = (w * 4) as i32;
        config.output.u.RGBA.size = data.len();
        libwebp_sys::WebPDecode(bytes.as_ptr(), bytes.len(), &mut config)
            == libwebp_sys::VP8StatusCode::VP8_STATUS_OK
    };
    ok.then_some(Rgba { w, h, data })
}

/// Salvage the readable part of a truncated or corrupt image.
fn recover(bytes: &[u8], format: Format) -> Option<Rgba> {
    match format {
        Format::Jpeg => recover_jpeg(bytes),
        Format::Png => recover_png(bytes),
        _ => None,
    }
}

fn recover_jpeg(bytes: &[u8]) -> Option<Rgba> {
    use zune_core::bytestream::ZCursor;
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::DecoderOptions;
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    check_pixels(w.into(), h.into()).ok()?;
    let mut data = vec![0u8; w as usize * h as usize * 4];
    // Rows decoded before the damage stay in the buffer; the rest is left gray.
    for px in data.as_chunks_mut::<4>().0.iter_mut() {
        px.copy_from_slice(&[128, 128, 128, 255]);
    }
    let result = decoder.decode_into(&mut data);
    let untouched = data
        .as_chunks::<4>()
        .0
        .iter()
        .all(|px| *px == [128, 128, 128, 255]);
    (result.is_ok() || !untouched).then_some(Rgba { w, h, data })
}

fn recover_png(bytes: &[u8]) -> Option<Rgba> {
    use image::ImageDecoder;
    let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (w, h) = decoder.dimensions();
    check_pixels(w.into(), h.into()).ok()?;
    let color = decoder.color_type();
    let mut raw = vec![0u8; decoder.total_bytes() as usize];
    // The decoder fills rows in order; an error leaves the rows read so far.
    let _ = decoder.read_image(&mut raw);
    if raw.iter().all(|b| *b == 0) {
        return None;
    }
    let data: Vec<u8> = match color {
        image::ColorType::Rgba8 => raw,
        image::ColorType::Rgb8 => raw
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        image::ColorType::L8 => raw.iter().flat_map(|&l| [l, l, l, 255]).collect(),
        image::ColorType::La8 => raw
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        _ => return None,
    };
    Some(Rgba { w, h, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> image::RgbImage {
        image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 90])
        })
    }

    fn encode(img: &image::RgbImage, format: image::ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn sniffs_content_not_extension() {
        let img = gradient(40, 30);
        for (format, expect) in [
            (image::ImageFormat::Jpeg, Format::Jpeg),
            (image::ImageFormat::Png, Format::Png),
            (image::ImageFormat::Bmp, Format::Bmp),
            (image::ImageFormat::Tiff, Format::Tiff),
            (image::ImageFormat::Gif, Format::Gif),
        ] {
            let bytes = encode(&img, format);
            assert_eq!(sniff(&bytes), Some(expect));
            let d = decode(&bytes).unwrap();
            assert_eq!(
                (d.img.w, d.img.h, d.damaged, d.format),
                (40, 30, false, expect)
            );
        }
        // TGA has no signature and is still opened.
        let tga = encode(&img, image::ImageFormat::Tga);
        assert_eq!((sniff(&tga), decode(&tga).unwrap().img.w), (None, 40));
        assert!(wrong_extension("page.jpg", Format::Png));
        assert!(!wrong_extension("page.JPEG", Format::Jpeg));
        assert!(wrong_extension("noext", Format::Png));
        assert_eq!(sniff(b"\0\0\0\x1cftypavif\0\0\0\0"), Some(Format::Avif));
        // A header with no picture behind it: reported, never a crash.
        assert!(decode(b"\0\0\0\x1cftypavif\0\0\0\0").is_err());
        assert!(decode(b"definitely not an image").is_err());
    }

    #[test]
    fn recovers_part_of_truncated_images() {
        let img = gradient(240, 320);
        for format in [image::ImageFormat::Jpeg, image::ImageFormat::Png] {
            let bytes = encode(&img, format);
            let cut = &bytes[..bytes.len() * 6 / 10];
            let d = decode(cut).unwrap_or_else(|e| panic!("{format:?}: {e:#}"));
            assert!(d.damaged, "{format:?}");
            assert_eq!((d.img.w, d.img.h), (240, 320));
            // The top of the picture survived: its first row still looks like the gradient.
            let px = |x: usize| d.img.data[x * 4] as i32;
            assert!(px(200) - px(10) > 120, "{format:?}: {} {}", px(10), px(200));
        }
    }
}
