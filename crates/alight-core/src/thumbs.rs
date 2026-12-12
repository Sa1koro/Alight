//! Thumbnails and large previews, written to the library cache only.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{bail, Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageReader};

use crate::media::MediaClass;
use crate::tools;

pub const THUMB_EDGE: u32 = 480;
pub const PREVIEW_EDGE: u32 = 2048;

pub struct Source<'a> {
    pub path: &'a Path,
    pub class: MediaClass,
    /// Low-resolution proxy to prefer for video frames (Insta360 LRV).
    pub proxy: Option<&'a Path>,
    pub orientation: Option<i64>,
}

pub fn cache_path(cache_dir: &Path, sub: &str, asset_id: i64) -> PathBuf {
    cache_dir
        .join(sub)
        .join(format!("{:02x}", asset_id % 256))
        .join(format!("{asset_id}.jpg"))
}

/// Render a JPEG no larger than `edge` pixels on its long side. Returns its size.
pub fn render(src: &Source, edge: u32, out: &Path) -> Result<(u32, u32)> {
    let img = decode(src, edge)?;
    let img = if img.width() > edge || img.height() > edge {
        img.thumbnail(edge, edge)
    } else {
        img
    };
    let rgb = img.to_rgb8();
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Unique temp name: the background pass and an on-demand request may render the same asset at once.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = out.with_extension(format!("{:?}.{nonce}.tmp", std::thread::current().id()).replace(['(', ')'], ""));
    {
        let mut buf = Vec::new();
        JpegEncoder::new_with_quality(&mut buf, 80).encode_image(&rgb)?;
        std::fs::write(&tmp, &buf)?;
    }
    std::fs::rename(&tmp, out)?;
    Ok((rgb.width(), rgb.height()))
}

/// Decode a JPEG at the smallest DCT scale that is still at least `edge` on its long side.
pub fn decode_jpeg_scaled(path: &Path, edge: u32) -> Result<DynamicImage> {
    use jpeg_decoder::{Decoder, PixelFormat};
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let mut dec = Decoder::new(file);
    dec.read_info()?;
    let info = dec.info().context("no JPEG header")?;
    let (w, h) = (info.width as u32, info.height as u32);
    // Ask for a box that keeps the long side >= edge, preserving the aspect ratio.
    let long = w.max(h).max(1);
    let k = (edge as f64 / long as f64).min(1.0);
    let req = |x: u32| ((x as f64 * k).ceil() as u16).max(1);
    let (sw, sh) = dec.scale(req(w), req(h))?;
    let pixels = dec.decode()?;
    let (sw, sh) = (sw as u32, sh as u32);
    let img = match dec.info().map(|i| i.pixel_format) {
        Some(PixelFormat::RGB24) => image::RgbImage::from_raw(sw, sh, pixels).map(DynamicImage::ImageRgb8),
        Some(PixelFormat::L8) => image::GrayImage::from_raw(sw, sh, pixels).map(DynamicImage::ImageLuma8),
        _ => None,
    };
    img.context("unsupported JPEG pixel format")
}

fn decode(src: &Source, edge: u32) -> Result<DynamicImage> {
    match src.class {
        MediaClass::Image | MediaClass::InstaPhoto => {
            let reader = ImageReader::open(src.path)?.with_guessed_format()?;
            // JPEG: decode straight at 1/2, 1/4 or 1/8 size (DCT scaling), ~10x faster for camera photos.
            if reader.format() == Some(image::ImageFormat::Jpeg) {
                if let Ok(mut img) = decode_jpeg_scaled(src.path, edge) {
                    orient(&mut img, src.orientation);
                    return Ok(img);
                }
            }
            let mut img = reader.decode()?;
            orient(&mut img, src.orientation);
            Ok(img)
        }
        MediaClass::ImageSpecial if is_float_hdr(src.path) => {
            // Radiance .hdr / OpenEXR: decode as linear float and tone-map, FFmpeg as fallback.
            match decode_float(src.path) {
                Ok(img) => Ok(tone_map(&img)),
                Err(_) => ffmpeg_frame(src.path, edge, false),
            }
        }
        MediaClass::Raw | MediaClass::ImageSpecial => {
            // Embedded previews first (fast, already rendered by the camera).
            for tag in ["-JpgFromRaw", "-PreviewImage", "-OtherImage"] {
                if let Ok(bytes) = exiftool_binary(src.path, tag) {
                    if bytes.len() > 1024 {
                        if let Ok(mut img) = image::load_from_memory(&bytes) {
                            if img.width().max(img.height()) >= 320 {
                                orient(&mut img, src.orientation);
                                return Ok(img);
                            }
                        }
                    }
                }
            }
            // HEIC / AVIF / EXR and friends through FFmpeg (it applies rotation itself).
            if let Ok(img) = ffmpeg_frame(src.path, edge, false) {
                return Ok(img);
            }
            if let Ok(bytes) = exiftool_binary(src.path, "-ThumbnailImage") {
                if let Ok(mut img) = image::load_from_memory(&bytes) {
                    orient(&mut img, src.orientation);
                    return Ok(img);
                }
            }
            bail!("no decoder could read this file")
        }
        MediaClass::Video | MediaClass::InstaVideo | MediaClass::InstaProxy => {
            let p = src.proxy.unwrap_or(src.path);
            ffmpeg_frame(p, edge, true).or_else(|_| ffmpeg_frame(src.path, edge, false))
        }
        _ => bail!("unsupported media class"),
    }
}

fn is_float_hdr(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("hdr") || e.eq_ignore_ascii_case("exr"))
        .unwrap_or(false)
}

fn decode_float(path: &Path) -> Result<DynamicImage> {
    let mut bytes = std::fs::read(path)?;
    // Some tools write the older "#?RGBE" magic; decoders only accept "#?RADIANCE".
    if let Some(end) = radiance_alias_len(&bytes) {
        bytes.splice(..end, b"#?RADIANCE".iter().copied());
    }
    Ok(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.decode()?)
}

/// Length of a non-standard Radiance magic line (without its newline), if present.
fn radiance_alias_len(b: &[u8]) -> Option<usize> {
    if !b.starts_with(b"#?") || b.starts_with(b"#?RADIANCE") {
        return None;
    }
    let nl = b.iter().take(64).position(|&c| c == b'\n')?;
    let magic = &b[2..nl];
    (!magic.is_empty() && magic.iter().all(|c| c.is_ascii_alphanumeric())).then_some(nl)
}

/// Linear scene-referred float pixels to display sRGB-ish 8-bit: Reinhard + gamma 2.2.
/// Exposure is set so the log-average luminance lands at middle grey.
pub fn tone_map(img: &DynamicImage) -> DynamicImage {
    let f = img.to_rgb32f();
    let (w, h) = f.dimensions();
    let px = f.as_raw();
    let mut log_sum = 0.0f64;
    let mut n = 0u64;
    for c in px.chunks_exact(3).step_by(7) {
        let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        if l.is_finite() && l >= 0.0 {
            log_sum += (1e-4 + l as f64).ln();
            n += 1;
        }
    }
    let avg = if n > 0 { (log_sum / n as f64).exp() as f32 } else { 0.18 };
    let exposure = if avg > 0.0 { 0.18 / avg } else { 1.0 };
    let mut out = image::RgbImage::new(w, h);
    for (o, c) in out.pixels_mut().zip(px.chunks_exact(3)) {
        for i in 0..3 {
            let v = (c[i] * exposure).max(0.0);
            let v = if v.is_finite() { v / (1.0 + v) } else { 1.0 };
            o.0[i] = (v.powf(1.0 / 2.2) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    DynamicImage::ImageRgb8(out)
}

fn orient(img: &mut DynamicImage, o: Option<i64>) {
    if let Some(o) = o.and_then(|o| u8::try_from(o).ok()).and_then(Orientation::from_exif) {
        img.apply_orientation(o);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radiance_magic_alias() {
        assert_eq!(radiance_alias_len(b"#?RGBE\nFORMAT=32-bit_rle_rgbe\n"), Some(6));
        assert_eq!(radiance_alias_len(b"#?RADIANCE\n"), None);
        assert_eq!(radiance_alias_len(b"\x89PNG"), None);
    }

    #[test]
    fn tone_map_keeps_size_and_range() {
        let mut f = image::Rgb32FImage::new(4, 2);
        f.put_pixel(0, 0, image::Rgb([100.0, 50.0, 0.0]));
        f.put_pixel(1, 0, image::Rgb([0.18, 0.18, 0.18]));
        let out = tone_map(&DynamicImage::ImageRgb32F(f)).to_rgb8();
        assert_eq!(out.dimensions(), (4, 2));
        assert!(out.get_pixel(0, 0).0[0] > out.get_pixel(1, 0).0[0]);
    }
}

fn exiftool_binary(path: &Path, tag: &str) -> Result<Vec<u8>> {
    let exe = tools::exiftool().context("ExifTool not found")?;
    let out = tools::quiet_command(&exe)
        .args(["-b", "-charset", "filename=utf8", "-api", "WindowsLongPath=1", tag])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if out.stdout.is_empty() {
        bail!("no {tag}");
    }
    Ok(out.stdout)
}

/// One frame as an image. `seek` grabs a frame one second in to skip black intros.
fn ffmpeg_frame(path: &Path, edge: u32, seek: bool) -> Result<DynamicImage> {
    let exe = tools::ffmpeg().context("FFmpeg not found")?;
    let mut cmd = tools::quiet_command(&exe);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if seek {
        cmd.args(["-ss", "1"]);
    }
    let scale = format!("scale='min({edge},iw)':'min({edge},ih)':force_original_aspect_ratio=decrease");
    let out = cmd
        .arg("-i")
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &scale,
            "-f",
            "image2pipe",
            "-vcodec",
            "mjpeg",
            "-q:v",
            "3",
            "-",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if out.stdout.is_empty() {
        if seek {
            return ffmpeg_frame(path, edge, false);
        }
        bail!("ffmpeg produced no frame");
    }
    Ok(
        image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Jpeg).or_else(|_| {
            image::ImageReader::new(Cursor::new(&out.stdout))
                .with_guessed_format()?
                .decode()
        })?,
    )
}
