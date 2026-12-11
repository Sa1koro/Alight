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
    let tmp = out.with_extension("tmp");
    {
        let mut buf = Vec::new();
        JpegEncoder::new_with_quality(&mut buf, 80).encode_image(&rgb)?;
        std::fs::write(&tmp, &buf)?;
    }
    std::fs::rename(&tmp, out)?;
    Ok((rgb.width(), rgb.height()))
}

fn decode(src: &Source, edge: u32) -> Result<DynamicImage> {
    match src.class {
        MediaClass::Image | MediaClass::InstaPhoto => {
            let mut img = ImageReader::open(src.path)?.with_guessed_format()?.decode()?;
            orient(&mut img, src.orientation);
            Ok(img)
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

fn orient(img: &mut DynamicImage, o: Option<i64>) {
    if let Some(o) = o.and_then(|o| u8::try_from(o).ok()).and_then(Orientation::from_exif) {
        img.apply_orientation(o);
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
