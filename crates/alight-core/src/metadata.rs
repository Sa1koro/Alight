//! Metadata extraction through a long-running ExifTool process (`-stay_open`).
//!
//! ExifTool is only ever asked to READ. No write options are used anywhere.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::tools;

/// Tags pulled with numeric values (-n) for indexing.
const INDEX_TAGS: &[&str] = &[
    "DateTimeOriginal",
    "OffsetTimeOriginal",
    "CreateDate",
    "CreationDate",
    "GPSLatitude",
    "GPSLongitude",
    "GPSAltitude",
    "Make",
    "Model",
    "LensModel",
    "ImageWidth",
    "ImageHeight",
    "ExifImageWidth",
    "ExifImageHeight",
    "Orientation",
    "Rotation",
    "Duration",
    "ContentIdentifier",
    "MotionPhoto",
    "ISO",
    "FNumber",
    "ExposureTime",
    "FocalLength",
    "FocalLengthIn35mmFormat",
    "Software",
    "MicroVideo",
    "FileType",
    "MIMEType",
    "ProjectionType",
];

pub struct ExifTool {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl ExifTool {
    pub fn spawn() -> Result<Self> {
        let exe = tools::exiftool().context("ExifTool not found (set ALIGHT_EXIFTOOL or put exiftool in tools/)")?;
        let mut child = tools::quiet_command(&exe)
            .args(["-stay_open", "True", "-@", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        // Drain warnings so the pipe never fills up.
        if let Some(err) = child.stderr.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    tracing::debug!("exiftool: {line}");
                }
            });
        }
        Ok(Self { child, stdin, stdout })
    }

    fn execute(&mut self, args: &[String]) -> Result<String> {
        for a in args {
            if a.contains('\n') {
                bail!("argument contains a newline: {a:?}");
            }
            writeln!(self.stdin, "{a}")?;
        }
        writeln!(self.stdin, "-execute")?;
        self.stdin.flush()?;
        let mut out = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            if self.stdout.read_line(&mut line)? == 0 {
                bail!("exiftool exited unexpectedly");
            }
            if line.trim_end() == "{ready}" {
                break;
            }
            out.push_str(&line);
        }
        Ok(out)
    }

    fn base_args() -> Vec<String> {
        [
            "-json",
            "-charset",
            "filename=utf8",
            "-api",
            "LargeFileSupport=1",
            "-api",
            "WindowsLongPath=1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    /// Read the indexed tags (numeric values) for a batch of files in one pass.
    /// `-fast` stops at the image data instead of scanning to the end of each file,
    /// which matters a lot on spinning disks.
    pub fn read_index(&mut self, files: &[PathBuf]) -> Result<HashMap<PathBuf, Value>> {
        let mut args = Self::base_args();
        args.extend(["-n", "-fast"].map(String::from));
        args.extend(INDEX_TAGS.iter().map(|t| format!("-{t}")));
        args.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
        let out = parse_array(&self.execute(&args)?);
        let mut by: HashMap<String, Value> = out
            .into_iter()
            .filter_map(|v| Some((v.get("SourceFile").and_then(Value::as_str).map(norm)?, v)))
            .collect();
        Ok(files
            .iter()
            .filter_map(|f| Some((f.clone(), by.remove(&norm(&f.to_string_lossy()))?)))
            .collect())
    }

    /// Read every tag of one file, grouped, for display. Called on demand.
    pub fn read_full(&mut self, file: &Path) -> Result<Option<Value>> {
        let mut args = Self::base_args();
        args.extend(["-G1", "-a", "-struct"].map(String::from));
        args.push(file.to_string_lossy().into_owned());
        Ok(parse_array(&self.execute(&args)?).into_iter().next())
    }
}

impl ExifTool {
    /// Embedded preview JPEGs (RAW files carry one to three of them), in no particular order.
    pub fn read_previews(&mut self, file: &Path) -> Result<Vec<Vec<u8>>> {
        use base64::Engine;
        let mut args = Self::base_args();
        args.extend(["-b", "-JpgFromRaw", "-PreviewImage", "-OtherImage", "-ThumbnailImage"].map(String::from));
        args.push(file.to_string_lossy().into_owned());
        let Some(v) = parse_array(&self.execute(&args)?).into_iter().next() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for tag in ["JpgFromRaw", "PreviewImage", "OtherImage", "ThumbnailImage"] {
            if let Some(b64) = v
                .get(tag)
                .and_then(Value::as_str)
                .and_then(|s| s.strip_prefix("base64:"))
            {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                    out.push(bytes);
                }
            }
        }
        Ok(out)
    }
}

// ---------- a small pool of ExifTool processes for thumbnail workers ----------

struct Pool {
    idle: Vec<ExifTool>,
    live: usize,
    keep: usize,
}

/// At most this many ExifTool processes run for previews; further callers wait their turn.
const POOL_MAX: usize = 8;

static POOL: std::sync::Mutex<Pool> = std::sync::Mutex::new(Pool {
    idle: Vec::new(),
    live: 0,
    keep: 2,
});
static POOL_FREE: std::sync::Condvar = std::sync::Condvar::new();

/// Borrow a long-running ExifTool (starting one costs most of a second on Windows).
pub fn with_pooled<R>(f: impl FnOnce(&mut ExifTool) -> Result<R>) -> Result<R> {
    let mut et = {
        let mut p = POOL.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(et) = p.idle.pop() {
                break et;
            }
            if p.live < POOL_MAX {
                p.live += 1;
                drop(p);
                match ExifTool::spawn() {
                    Ok(et) => break et,
                    Err(e) => {
                        POOL.lock().unwrap_or_else(|e| e.into_inner()).live -= 1;
                        POOL_FREE.notify_one();
                        return Err(e);
                    }
                }
            }
            p = POOL_FREE.wait(p).unwrap_or_else(|e| e.into_inner());
        }
    };
    let r = f(&mut et);
    let mut p = POOL.lock().unwrap_or_else(|e| e.into_inner());
    // A process that failed may be out of step with its output; let it go.
    if r.is_ok() && p.idle.len() < p.keep {
        p.idle.push(et);
    } else {
        p.live -= 1;
        drop(p);
        drop(et);
    }
    POOL_FREE.notify_one();
    r
}

/// How many idle processes to keep around: more during a thumbnail pass, few afterwards.
pub fn set_pool_keep(n: usize) {
    let extra: Vec<ExifTool> = {
        let mut p = POOL.lock().unwrap_or_else(|e| e.into_inner());
        p.keep = n.clamp(1, POOL_MAX);
        let keep = p.keep;
        let cut = p.idle.len().saturating_sub(keep);
        p.live -= cut;
        p.idle.drain(..cut).collect()
    };
    drop(extra);
    POOL_FREE.notify_all();
}

impl Drop for ExifTool {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "-stay_open\nFalse");
        let _ = self.stdin.flush();
        let _ = self.child.wait();
    }
}

fn norm(s: &str) -> String {
    s.replace('\\', "/")
}

fn parse_array(s: &str) -> Vec<Value> {
    match serde_json::from_str::<Value>(s.trim()) {
        Ok(Value::Array(a)) => a,
        _ => Vec::new(),
    }
}

/// Indexing fields extracted from the numeric JSON.
#[derive(Debug, Default, Clone)]
pub struct Extracted {
    pub date_time_original: Option<String>,
    pub offset_time_original: Option<String>,
    pub create_date: Option<String>,
    pub quicktime_creation_date: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub altitude: Option<f64>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub orientation: Option<i64>,
    pub duration_ms: Option<i64>,
    pub content_identifier: Option<String>,
    pub motion_photo: bool,
    pub file_type: Option<String>,
    pub iso: Option<i64>,
    pub f_number: Option<f64>,
    pub exposure_s: Option<f64>,
    pub focal_mm: Option<f64>,
    pub focal_35mm: Option<f64>,
    pub software: Option<String>,
    /// A whole sphere on one 2:1 picture. Partial panoramas from phones carry the same tag.
    pub equirect: bool,
}

fn s(v: &Value, k: &str) -> Option<String> {
    match v.get(k)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn f(v: &Value, k: &str) -> Option<f64> {
    match v.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl Extracted {
    pub fn from_numeric(v: &Value) -> Self {
        let lat = f(v, "GPSLatitude");
        let lon = f(v, "GPSLongitude");
        // 0,0 is almost always "no fix" rather than the Gulf of Guinea.
        let has_gps =
            matches!((lat, lon), (Some(a), Some(b)) if (a != 0.0 || b != 0.0) && a.abs() <= 90.0 && b.abs() <= 180.0);
        let mut width = f(v, "ExifImageWidth").or_else(|| f(v, "ImageWidth")).map(|x| x as i64);
        let mut height = f(v, "ExifImageHeight")
            .or_else(|| f(v, "ImageHeight"))
            .map(|x| x as i64);
        let mut orientation = f(v, "Orientation").map(|x| x as i64);
        let heif = matches!(
            s(v, "FileType").as_deref(),
            Some("HEIC" | "HEIF" | "HIF" | "AVIF" | "HEICS" | "HEIFS")
        );
        if let Some(rot) = f(v, "Rotation") {
            orientation = if heif {
                // HEIF stores a counter-clockwise rotation and viewers ignore the EXIF value.
                match rot as i64 {
                    90 => Some(8),
                    180 => Some(3),
                    270 => Some(6),
                    _ => Some(1),
                }
            } else {
                // Videos express rotation in clockwise degrees; map 90/270 to EXIF orientations 6/8.
                match rot as i64 {
                    90 => Some(6),
                    180 => Some(3),
                    270 => Some(8),
                    _ => orientation,
                }
            };
        }
        if width == Some(0) {
            width = None;
        }
        if height == Some(0) {
            height = None;
        }
        Extracted {
            date_time_original: s(v, "DateTimeOriginal"),
            offset_time_original: s(v, "OffsetTimeOriginal"),
            create_date: s(v, "CreateDate"),
            quicktime_creation_date: s(v, "CreationDate"),
            latitude: if has_gps { lat } else { None },
            longitude: if has_gps { lon } else { None },
            altitude: if has_gps { f(v, "GPSAltitude") } else { None },
            make: s(v, "Make"),
            model: s(v, "Model"),
            lens: s(v, "LensModel"),
            width,
            height,
            orientation,
            duration_ms: f(v, "Duration").map(|d| (d * 1000.0) as i64),
            content_identifier: s(v, "ContentIdentifier"),
            motion_photo: f(v, "MotionPhoto").map(|x| x > 0.0).unwrap_or(false)
                || f(v, "MicroVideo").map(|x| x > 0.0).unwrap_or(false),
            file_type: s(v, "FileType"),
            iso: f(v, "ISO").filter(|x| *x > 0.0).map(|x| x as i64),
            f_number: f(v, "FNumber").filter(|x| *x > 0.0),
            exposure_s: f(v, "ExposureTime").filter(|x| *x > 0.0),
            focal_mm: f(v, "FocalLength").filter(|x| *x > 0.0),
            focal_35mm: f(v, "FocalLengthIn35mmFormat").filter(|x| *x > 0.0),
            software: s(v, "Software"),
            equirect: s(v, "ProjectionType").is_some_and(|p| p.eq_ignore_ascii_case("equirectangular"))
                && matches!((width, height), (Some(w), Some(h)) if (w - 2 * h).abs() * 50 <= w),
        }
    }
}

/// Google Takeout `*.json` sidecar: photoTakenTime and geoData.
pub fn read_takeout_sidecar(path: &Path) -> Option<(Option<i64>, Option<(f64, f64)>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let ts = v.pointer("/photoTakenTime/timestamp").and_then(|t| match t {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    });
    let geo = (|| {
        let lat = v.pointer("/geoData/latitude")?.as_f64()?;
        let lon = v.pointer("/geoData/longitude")?.as_f64()?;
        (lat != 0.0 || lon != 0.0).then_some((lat, lon))
    })();
    (ts.is_some() || geo.is_some()).then_some((ts, geo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_numeric() {
        let v: Value = serde_json::json!({
            "SourceFile": "a.jpg", "DateTimeOriginal": "2019:03:04 10:20:30", "GPSLatitude": 31.23,
            "GPSLongitude": 121.47, "Orientation": 6, "Duration": 2.5, "ContentIdentifier": "ABC"
        });
        let e = Extracted::from_numeric(&v);
        assert_eq!(e.latitude, Some(31.23));
        assert_eq!(e.orientation, Some(6));
        assert_eq!(e.duration_ms, Some(2500));
        let none = Extracted::from_numeric(&serde_json::json!({"GPSLatitude": 0, "GPSLongitude": 0}));
        assert_eq!(none.latitude, None);
        let sphere = |w: i64, h: i64| {
            let v = serde_json::json!({"ProjectionType": "equirectangular", "ImageWidth": w, "ImageHeight": h});
            Extracted::from_numeric(&v).equirect
        };
        assert!(sphere(6080, 3040) && !sphere(9000, 2000));
        let partial = Extracted::from_numeric(&serde_json::json!({"GPSLatitude": 10.0}));
        assert_eq!(partial.latitude, None);
    }

    #[test]
    fn rotation_direction() {
        let o = |v: Value| Extracted::from_numeric(&v).orientation;
        // iPhone portrait photo: irot 270 (counter-clockwise) and EXIF 6 agree.
        assert_eq!(
            o(serde_json::json!({"FileType": "HEIC", "Rotation": 270, "Orientation": 6})),
            Some(6)
        );
        assert_eq!(o(serde_json::json!({"FileType": "HEIC", "Rotation": 90})), Some(8));
        // No rotation box: the stale EXIF value must not rotate the picture.
        assert_eq!(
            o(serde_json::json!({"FileType": "HEIC", "Rotation": 0, "Orientation": 6})),
            Some(1)
        );
        assert_eq!(o(serde_json::json!({"FileType": "MOV", "Rotation": 90})), Some(6));
        assert_eq!(o(serde_json::json!({"FileType": "JPEG", "Orientation": 8})), Some(8));
    }
}
