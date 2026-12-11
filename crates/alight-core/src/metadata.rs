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
    "MicroVideo",
    "FileType",
    "MIMEType",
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

    /// Read metadata for a batch of files. Returns, per input path,
    /// (full grouped JSON for display, numeric JSON for indexing).
    pub fn read(&mut self, files: &[PathBuf]) -> Result<HashMap<PathBuf, (Value, Value)>> {
        let mut full_args: Vec<String> = [
            "-json",
            "-G1",
            "-a",
            "-struct",
            "-charset",
            "filename=utf8",
            "-api",
            "LargeFileSupport=1",
            "-api",
            "WindowsLongPath=1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let mut num_args: Vec<String> = [
            "-json",
            "-n",
            "-charset",
            "filename=utf8",
            "-api",
            "LargeFileSupport=1",
            "-api",
            "WindowsLongPath=1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        num_args.extend(INDEX_TAGS.iter().map(|t| format!("-{t}")));
        for f in files {
            let s = f.to_string_lossy().into_owned();
            full_args.push(s.clone());
            num_args.push(s);
        }
        let full = parse_array(&self.execute(&full_args)?);
        let num = parse_array(&self.execute(&num_args)?);

        let key = |v: &Value| v.get("SourceFile").and_then(Value::as_str).map(norm);
        let mut num_by: HashMap<String, Value> = num.into_iter().filter_map(|v| Some((key(&v)?, v))).collect();
        let mut full_by: HashMap<String, Value> = full.into_iter().filter_map(|v| Some((key(&v)?, v))).collect();
        let mut out = HashMap::new();
        for f in files {
            let k = norm(&f.to_string_lossy());
            if let Some(n) = num_by.remove(&k) {
                let fu = full_by.remove(&k).unwrap_or(Value::Null);
                out.insert(f.clone(), (fu, n));
            }
        }
        Ok(out)
    }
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
        // Videos express rotation in degrees; map 90/270 to EXIF orientations 6/8.
        if let Some(rot) = f(v, "Rotation") {
            orientation = match rot as i64 {
                90 => Some(6),
                180 => Some(3),
                270 => Some(8),
                _ => orientation,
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
        let partial = Extracted::from_numeric(&serde_json::json!({"GPSLatitude": 10.0}));
        assert_eq!(partial.latitude, None);
    }
}
