//! Thumbnails and large previews, written to the library cache only.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{bail, Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageReader};

use crate::media::MediaClass;
use crate::picture::PictureEdit;
use crate::tools;

pub const THUMB_EDGE: u32 = 480;
pub const PREVIEW_EDGE: u32 = 2048;

pub struct Source<'a> {
    pub path: &'a Path,
    pub class: MediaClass,
    /// Low-resolution proxy to prefer for video frames (Insta360 LRV).
    pub proxy: Option<&'a Path>,
    pub orientation: Option<i64>,
    /// Video half of a Live Photo: one of its frames stands in when the still cannot be decoded.
    pub live_video: Option<&'a Path>,
    /// Pixel size from the metadata, to notice a decoder that only returned one tile of a HEIC.
    pub expect: Option<(u32, u32)>,
    /// Turned or cropped by the user.
    pub edit: Option<PictureEdit>,
}

impl<'a> Source<'a> {
    pub fn new(path: &'a Path, class: MediaClass) -> Self {
        Source {
            path,
            class,
            proxy: None,
            orientation: None,
            live_video: None,
            expect: None,
            edit: None,
        }
    }
}

pub fn cache_path(cache_dir: &Path, sub: &str, asset_id: i64) -> PathBuf {
    cache_dir
        .join(sub)
        .join(format!("{:02x}", asset_id % 256))
        .join(format!("{asset_id}.jpg"))
}

/// `edge` value for "keep the original resolution".
pub const FULL_EDGE: u32 = u32::MAX;

/// The picture as it is shown, no larger than `edge` pixels on its long side.
pub fn picture(src: &Source, edge: u32) -> Result<DynamicImage> {
    let img = match &src.edit {
        Some(e) => e.apply(decode(src, e.source_edge(edge))?),
        None => decode(src, edge)?,
    };
    Ok(if img.width() > edge || img.height() > edge {
        img.thumbnail(edge, edge)
    } else {
        img
    })
}

/// Render a JPEG no larger than `edge` pixels on its long side. Returns its size.
pub fn render(src: &Source, edge: u32, out: &Path) -> Result<(u32, u32)> {
    let rgb = picture(src, edge)?.to_rgb8();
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
        let quality = if edge <= THUMB_EDGE { 80 } else { 88 };
        let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
        // An edited photo stands in for the original on the screen: keep its colours exact.
        if let Some(icc) = src.edit.as_ref().and_then(|_| jpeg_profile(src.path)) {
            let _ = image::ImageEncoder::set_icc_profile(&mut encoder, icc);
        }
        encoder.encode_image(&rgb)?;
        std::fs::write(&tmp, &buf)?;
    }
    std::fs::rename(&tmp, out)?;
    Ok((rgb.width(), rgb.height()))
}

/// Decode a JPEG at the smallest DCT scale that is still at least `edge` on its long side.
pub fn decode_jpeg_scaled(path: &Path, edge: u32) -> Result<DynamicImage> {
    jpeg_scaled(std::io::BufReader::new(std::fs::File::open(path)?), edge)
}

fn jpeg_scaled<R: std::io::Read>(reader: R, edge: u32) -> Result<DynamicImage> {
    use jpeg_decoder::{Decoder, PixelFormat};
    let mut dec = Decoder::new(reader);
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

/// JPEG bytes in memory, DCT-scaled when possible.
fn jpeg_bytes(bytes: &[u8], edge: u32) -> Result<DynamicImage> {
    jpeg_scaled(Cursor::new(bytes), edge).or_else(|_| Ok(image::load_from_memory(bytes)?))
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    dec.read_info().ok()?;
    dec.info().map(|i| (i.width as u32, i.height as u32))
}

/// Colour profile of a JPEG file (Display P3 on phones).
fn jpeg_profile(path: &Path) -> Option<Vec<u8>> {
    let mut dec = jpeg_decoder::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    dec.read_info().ok()?;
    dec.icc_profile()
}

fn ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// HEIF containers (HEVC or AV1 inside): stills that FFmpeg decodes and rotates itself.
fn is_heif(path: &Path) -> bool {
    matches!(ext_lower(path).as_str(), "heic" | "heif" | "hif" | "avif")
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
            let mut img = reader.decode().context("图片文件损坏或不完整")?;
            orient(&mut img, src.orientation);
            Ok(img)
        }
        MediaClass::ImageSpecial if is_float_hdr(src.path) => {
            // Radiance .hdr / OpenEXR: decode as linear float and tone-map, FFmpeg as fallback.
            match decode_float(src.path) {
                Ok(img) => Ok(tone_map(&img)),
                Err(_) => ffmpeg_still(src.path, edge),
            }
        }
        MediaClass::ImageSpecial if is_heif(src.path) => decode_heif(src, edge),
        MediaClass::Raw | MediaClass::ImageSpecial => {
            // Embedded previews first (fast, already rendered by the camera).
            let mut why = Vec::new();
            let previews = embedded_previews(src.path).unwrap_or_else(|e| {
                why.push(format!("{e:#}"));
                Vec::new()
            });
            if let Some(mut img) = pick_preview(&previews, edge, 320) {
                orient(&mut img, src.orientation);
                return Ok(img);
            }
            // JXL, PSD, some DNG and friends through FFmpeg.
            match ffmpeg_still(src.path, edge) {
                Ok(img) => return Ok(img),
                Err(e) => why.push(format!("{e:#}")),
            }
            if let Some(mut img) = pick_preview(&previews, edge, 1) {
                orient(&mut img, src.orientation);
                return Ok(img);
            }
            why.insert(0, "文件里没有内嵌预览图".into());
            bail!("{}", why.join("；"))
        }
        MediaClass::Video | MediaClass::InstaVideo | MediaClass::InstaProxy => {
            let p = src.proxy.unwrap_or(src.path);
            ffmpeg_frame(p, edge, true).or_else(|e| {
                if p == src.path {
                    Err(e)
                } else {
                    ffmpeg_frame(src.path, edge, true)
                }
            })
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

/// Whether a decoded picture of size `got` can be the photo itself, whose pixel size according
/// to the metadata is `want`. An FFmpeg that cannot put a tiled HEIC together does not fail: it
/// hands back another image stored in the file, a single 512 px tile or the grey HDR gain map /
/// depth map (half size, dark, not rotated). Those must never become the thumbnail.
fn is_whole_picture(got: Option<(u32, u32)>, want: Option<(u32, u32)>) -> bool {
    let (Some((gw, gh)), Some((ww, wh))) = (got, want) else {
        return true;
    };
    // Long sides, so a rotated result still matches.
    let (got, want) = (gw.max(gh) as u64, ww.max(wh) as u64);
    want < 64 || got * 3 >= want * 2
}

/// iPhone and camera HEIC / AVIF. FFmpeg puts the tiles together and applies the rotation stored
/// in the file, so its output is shown as it is.
fn decode_heif(src: &Source, edge: u32) -> Result<DynamicImage> {
    let mut why = Vec::new();
    match ffmpeg_still_bytes(src.path) {
        Ok(bytes) => {
            let got = jpeg_size(&bytes);
            if is_whole_picture(got, src.expect) {
                match jpeg_bytes(&bytes, edge) {
                    Ok(img) => return Ok(img),
                    Err(e) => why.push(format!("{e:#}")),
                }
            } else {
                let ((gw, gh), (ww, wh)) = (got.unwrap_or_default(), src.expect.unwrap_or_default());
                why.push(format!(
                    "FFmpeg 交回来的不是照片本身，而是文件里 {gw}×{gh} 的局部或辅助图（原图 {ww}×{wh}）"
                ));
            }
        }
        Err(e) => why.push(format!("{e:#}")),
    }
    if let Ok(previews) = embedded_previews(src.path) {
        if let Some(mut img) = pick_preview(&previews, edge, 320) {
            orient(&mut img, src.orientation);
            return Ok(img);
        }
    }
    // Live Photo: the video half shows the same moment.
    if let Some(v) = src.live_video {
        match ffmpeg_frame(v, edge, false) {
            Ok(img) => return Ok(img),
            Err(e) => why.push(format!("实况视频也无法取帧：{e:#}")),
        }
    }
    if let Some(info) = tools::ffmpeg_info().filter(|i| !i.heif_tiles) {
        why.insert(
            0,
            format!(
                "当前 FFmpeg（{}）太旧，读不了 iPhone 的 HEIC，请升级到 7.1 或更新",
                info.version
            ),
        );
    }
    bail!("{}", why.join("；"))
}

/// Embedded JPEG previews of a RAW (or similar) file, read in one ExifTool call.
fn embedded_previews(path: &Path) -> Result<Vec<Vec<u8>>> {
    crate::metadata::with_pooled(|et| et.read_previews(path))
}

/// The smallest preview that is still at least `edge` on its long side, else the largest.
/// Previews under `min_long` pixels are ignored.
fn pick_preview(previews: &[Vec<u8>], edge: u32, min_long: u32) -> Option<DynamicImage> {
    let mut sized: Vec<(u32, &Vec<u8>)> = previews
        .iter()
        .filter(|b| b.len() > 512)
        .filter_map(|b| jpeg_size(b).map(|(w, h)| (w.max(h), b)))
        .filter(|(long, _)| *long >= min_long)
        .collect();
    sized.sort_by_key(|(long, _)| *long);
    let enough = sized.iter().position(|(long, _)| *long >= edge);
    let order: Vec<usize> = match enough {
        Some(i) => (i..sized.len()).chain((0..i).rev()).collect(),
        None => (0..sized.len()).rev().collect(),
    };
    order.into_iter().find_map(|i| jpeg_bytes(sized[i].1, edge).ok())
}

/// Run FFmpeg and return what it wrote to stdout. Its error output becomes the error message.
fn ffmpeg_stdout(args: &[&std::ffi::OsStr]) -> Result<Vec<u8>> {
    let exe = tools::ffmpeg().context("没有找到 FFmpeg（HEIC、视频等格式需要它）")?;
    let out = tools::quiet_command(&exe)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("无法启动 {}", exe.display()))?;
    if out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .find(|l| !l.starts_with("Error opening output") && !l.starts_with("Conversion failed"))
            .unwrap_or("没有输出画面");
        // "[mov,mp4 @ 0x55d0c0ffee00] moov atom not found": the address is noise.
        let line = match line.split_once("] ") {
            Some((tag, rest)) if tag.starts_with('[') && tag.contains(" @ ") => rest,
            _ => line,
        };
        let line: String = line.chars().take(240).collect();
        bail!("FFmpeg 报错：{line}");
    }
    Ok(out.stdout)
}

/// A still image through FFmpeg at its full size; scaling happens here. No `-vf`: FFmpeg
/// refuses simple filters on images it assembles from tiles (every iPhone HEIC).
fn ffmpeg_still_bytes(path: &Path) -> Result<Vec<u8>> {
    let o = std::ffi::OsStr::new;
    ffmpeg_stdout(&[
        o("-i"),
        path.as_os_str(),
        o("-frames:v"),
        o("1"),
        o("-f"),
        o("image2pipe"),
        o("-vcodec"),
        o("mjpeg"),
        o("-q:v"),
        o("2"),
        o("-"),
    ])
}

fn ffmpeg_still(path: &Path, edge: u32) -> Result<DynamicImage> {
    jpeg_bytes(&ffmpeg_still_bytes(path)?, edge)
}

/// One video frame, scaled by FFmpeg. `seek` grabs a frame one second in to skip black intros.
fn ffmpeg_frame(path: &Path, edge: u32, seek: bool) -> Result<DynamicImage> {
    let o = std::ffi::OsStr::new;
    let edge = edge.min(8192);
    let scale = format!("scale='min({edge},iw)':'min({edge},ih)':force_original_aspect_ratio=decrease");
    let mut args = Vec::new();
    if seek {
        args.extend([o("-ss"), o("1")]);
    }
    args.extend([
        o("-i"),
        path.as_os_str(),
        o("-map"),
        o("0:v:0"),
        o("-frames:v"),
        o("1"),
        o("-vf"),
        o(&scale),
        o("-f"),
        o("image2pipe"),
        o("-vcodec"),
        o("mjpeg"),
        o("-q:v"),
        o("3"),
        o("-"),
    ]);
    match ffmpeg_stdout(&args) {
        Ok(bytes) => jpeg_bytes(&bytes, edge),
        // Clips shorter than a second have no frame there.
        Err(_) if seek => ffmpeg_frame(path, edge, false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auxiliary_images_are_not_the_photo() {
        let photo = Some((4032, 3024));
        assert!(is_whole_picture(Some((4032, 3024)), photo));
        assert!(is_whole_picture(Some((3024, 4032)), photo), "rotated by the decoder");
        assert!(is_whole_picture(Some((4000, 3000)), photo), "cropped a little");
        assert!(
            !is_whole_picture(Some((2016, 1512)), photo),
            "HDR gain map (FFmpeg 7.0)"
        );
        assert!(!is_whole_picture(Some((768, 576)), photo), "depth map");
        assert!(!is_whole_picture(Some((512, 512)), photo), "one tile");
        assert!(
            is_whole_picture(Some((512, 512)), None),
            "size unknown: nothing to compare with"
        );
        assert!(is_whole_picture(None, photo));
    }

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
