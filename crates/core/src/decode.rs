//! Image decoding and scaling. The format is always detected from the
//! file's first bytes, never from its extension.

use anyhow::{anyhow, Result};
use fast_image_resize as fr;

/// A decoded image: tightly packed RGBA8.
#[derive(Clone)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Rgba {
    pub fn bytes(&self) -> usize {
        self.data.len()
    }
}

/// Detect the real format from the content.
pub fn sniff(bytes: &[u8]) -> Option<image::ImageFormat> {
    image::guess_format(bytes).ok()
}

/// Decode a whole still image.
pub fn decode(bytes: &[u8]) -> Result<Rgba> {
    Ok(crate::formats::decode(bytes)?.img)
}

/// Frames of an animated image with their display times in milliseconds, as written in
/// the file (see `shown_delay_ms` for how they are played).
pub struct Animation {
    pub frames: Vec<Rgba>,
    pub delays_ms: Vec<u32>,
}

/// Decoded animations are capped so one huge GIF cannot exhaust memory.
const MAX_ANIMATION_BYTES: usize = 384 << 20;

/// Decode every frame of an animated GIF or WebP. Returns `None` for a still
/// image (or a format without animation), which then takes the normal path.
pub fn decode_animation(bytes: &[u8]) -> Result<Option<Animation>> {
    crate::formats::guarded(|| read_animation(bytes))
}

fn read_animation(bytes: &[u8]) -> Result<Option<Animation>> {
    use image::{AnimationDecoder, ImageDecoder};
    let fits = |(w, h): (u32, u32)| crate::formats::check_pixels(w.into(), h.into());
    let cursor = std::io::Cursor::new(bytes);
    let frames = match sniff(bytes) {
        Some(image::ImageFormat::Gif) => {
            let decoder = image::codecs::gif::GifDecoder::new(cursor)?;
            fits(decoder.dimensions())?;
            decoder.into_frames()
        }
        Some(image::ImageFormat::WebP) => {
            let decoder = image::codecs::webp::WebPDecoder::new(cursor)?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            fits(decoder.dimensions())?;
            decoder.into_frames()
        }
        _ => return Ok(None),
    };
    let mut anim = Animation {
        frames: Vec::new(),
        delays_ms: Vec::new(),
    };
    let mut total = 0;
    for frame in frames {
        // A damaged tail still leaves the frames before it playable.
        let Ok(frame) = frame else { break };
        let (num, den) = frame.delay().numer_denom_ms();
        let ms = num.checked_div(den).unwrap_or(0);
        let buf = frame.into_buffer();
        total += buf.as_raw().len();
        if total > MAX_ANIMATION_BYTES {
            break;
        }
        // As written: the reader decides how short ones are played (see shown_delay_ms).
        anim.delays_ms.push(ms);
        anim.frames.push(Rgba {
            w: buf.width(),
            h: buf.height(),
            data: buf.into_raw(),
        });
    }
    Ok((anim.frames.len() > 1).then_some(anim))
}

/// The largest size with the same aspect ratio that fits in `max_w` x `max_h`
/// without upscaling.
pub fn fit_within(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let s = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    (
        ((w as f64 * s).round() as u32).max(1),
        ((h as f64 * s).round() as u32).max(1),
    )
}

/// Resampling filters the reader can use when fitting a page to the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Filter {
    Nearest,
    Bilinear,
    Bicubic,
    Mitchell,
    Lanczos,
}

impl Filter {
    pub const ALL: [Filter; 5] = [
        Filter::Nearest,
        Filter::Bilinear,
        Filter::Bicubic,
        Filter::Mitchell,
        Filter::Lanczos,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Filter::Nearest => "Nearest neighbor",
            Filter::Bilinear => "Bilinear",
            Filter::Bicubic => "Bicubic (Catmull-Rom)",
            Filter::Mitchell => "Mitchell",
            Filter::Lanczos => "Lanczos",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Filter::Nearest => "nearest",
            Filter::Bilinear => "bilinear",
            Filter::Bicubic => "bicubic",
            Filter::Mitchell => "mitchell",
            Filter::Lanczos => "lanczos",
        }
    }

    pub fn from_id(s: &str) -> Filter {
        Filter::ALL
            .into_iter()
            .find(|f| f.id() == s)
            .unwrap_or(Filter::Lanczos)
    }
}

/// High-quality (Lanczos) resize.
pub fn resize(src: Rgba, w: u32, h: u32) -> Result<Rgba> {
    resize_with(src, w, h, Filter::Lanczos)
}

/// Resize with a chosen filter.
pub fn resize_with(src: Rgba, w: u32, h: u32, filter: Filter) -> Result<Rgba> {
    if src.w == w && src.h == h {
        return Ok(src);
    }
    let alg = match filter {
        Filter::Nearest => fr::ResizeAlg::Nearest,
        Filter::Bilinear => fr::ResizeAlg::Convolution(fr::FilterType::Bilinear),
        Filter::Bicubic => fr::ResizeAlg::Convolution(fr::FilterType::CatmullRom),
        Filter::Mitchell => fr::ResizeAlg::Convolution(fr::FilterType::Mitchell),
        Filter::Lanczos => fr::ResizeAlg::Convolution(fr::FilterType::Lanczos3),
    };
    let src_img = fr::images::Image::from_vec_u8(src.w, src.h, src.data, fr::PixelType::U8x4)?;
    let mut dst = fr::images::Image::new(w, h, fr::PixelType::U8x4);
    fr::Resizer::new().resize(
        &src_img,
        &mut dst,
        &fr::ResizeOptions::new().resize_alg(alg),
    )?;
    Ok(Rgba {
        w,
        h,
        data: dst.into_vec(),
    })
}

/// Decode and shrink to fit `max_w` x `max_h`. Returns the image and the
/// original dimensions.
pub fn decode_fit(bytes: &[u8], max_w: u32, max_h: u32) -> Result<(Rgba, (u32, u32))> {
    let full = decode(bytes)?;
    let orig = (full.w, full.h);
    let (w, h) = fit_within(full.w, full.h, max_w, max_h);
    Ok((resize(full, w, h)?, orig))
}

/// Encode as lossy WebP (thumbnails).
pub fn encode_webp(img: &Rgba, quality: f32) -> Vec<u8> {
    webp::Encoder::from_rgba(&img.data, img.w, img.h)
        .encode(quality)
        .to_vec()
}

pub fn decode_webp(bytes: &[u8]) -> Result<Rgba> {
    let img = webp::Decoder::new(bytes)
        .decode()
        .ok_or_else(|| anyhow!("bad WebP data"))?;
    let (w, h) = (img.width(), img.height());
    let data = if img.is_alpha() {
        img.to_vec()
    } else {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for px in img.as_chunks::<3>().0.iter() {
            out.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        out
    };
    Ok(Rgba { w, h, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_aspect_and_never_upscales() {
        assert_eq!(fit_within(100, 50, 400, 400), (100, 50));
        assert_eq!(fit_within(1600, 2400, 400, 400), (267, 400));
        assert_eq!(fit_within(4000, 10, 400, 400), (400, 1));
    }

    #[test]
    fn animated_gif_frames_and_stills() {
        use image::codecs::gif::GifEncoder;
        let mut bytes = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut bytes);
            for shade in [0u8, 120, 250] {
                let img = image::RgbaImage::from_pixel(16, 12, image::Rgba([shade, 10, 10, 255]));
                let delay = image::Delay::from_numer_denom_ms(70, 1);
                enc.encode_frame(image::Frame::from_parts(img, 0, 0, delay))
                    .unwrap();
            }
        }
        let anim = decode_animation(&bytes).unwrap().expect("animated");
        assert_eq!(
            (anim.frames.len(), anim.frames[0].w, anim.frames[0].h),
            (3, 16, 12)
        );
        assert_eq!(anim.delays_ms, [70, 70, 70]);
        assert!(anim.frames[2].data[0] > 200);
        // The plain decoder still gives the first frame.
        assert_eq!(decode(&bytes).unwrap().w, 16);
        // A still image is not an animation.
        let still = encode_webp(
            &Rgba {
                w: 4,
                h: 4,
                data: vec![9; 64],
            },
            80.0,
        );
        assert!(decode_animation(&still).unwrap().is_none());
    }

    #[test]
    fn webp_round_trip_and_sniffing() {
        let mut img = Rgba {
            w: 64,
            h: 48,
            data: vec![0; 64 * 48 * 4],
        };
        for (i, px) in img.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px.copy_from_slice(&[(i % 64) as u8 * 4, (i / 64) as u8 * 5, 90, 255]);
        }
        let small = resize(img.clone(), 32, 24).unwrap();
        assert_eq!((small.w, small.h, small.data.len()), (32, 24, 32 * 24 * 4));
        let bytes = encode_webp(&img, 80.0);
        assert_eq!(sniff(&bytes), Some(image::ImageFormat::WebP));
        let back = decode_webp(&bytes).unwrap();
        assert_eq!((back.w, back.h, back.data.len()), (64, 48, img.data.len()));
        // The generic decoder sniffs content, so the same bytes decode there too.
        assert_eq!(decode(&bytes).unwrap().w, 64);
    }
}

/// How long a frame with `ms` written in the file is shown. `browser_timing`: as web
/// browsers do, which treat a delay under 20 ms (0 and 10 ms are common in GIFs) as 100 ms;
/// else as written, with at least 10 ms (GIF delays come in hundredths of a second).
pub fn shown_delay_ms(ms: u32, browser_timing: bool) -> u32 {
    if browser_timing && ms < 20 {
        100
    } else {
        ms.max(10)
    }
}

#[cfg(test)]
mod delay_tests {
    #[test]
    fn short_delays_play_as_browsers_do_or_as_written() {
        use super::shown_delay_ms;
        assert_eq!(
            (
                shown_delay_ms(0, true),
                shown_delay_ms(10, true),
                shown_delay_ms(20, true),
                shown_delay_ms(70, true)
            ),
            (100, 100, 20, 70)
        );
        assert_eq!(
            (
                shown_delay_ms(0, false),
                shown_delay_ms(10, false),
                shown_delay_ms(20, false),
                shown_delay_ms(70, false)
            ),
            (10, 10, 20, 70)
        );
    }
}
