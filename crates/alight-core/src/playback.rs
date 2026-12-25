//! Playing videos the browser cannot decode: what to do with a file and the FFmpeg command for it.
//!
//! Three outcomes: the file can be sent as it is, its streams can be repacked into MP4 without
//! re-encoding (fast, lossless), or the picture is re-encoded to H.264. Output always goes to the
//! library cache; media folders are only read.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;

use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tools::{self, FfmpegInfo, Tool};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct MediaSettings {
    /// auto | software | nvenc | qsv | amf
    pub video_encoder: String,
    /// Let the graphics card decode the source while transcoding.
    pub hw_decode: bool,
    /// Longest allowed short side of transcoded video (1080 = "1080p"); 0 keeps the source size.
    pub max_height: u32,
    /// Program or folder; empty = find it automatically.
    pub ffmpeg_path: String,
    pub exiftool_path: String,
}

impl Default for MediaSettings {
    fn default() -> Self {
        MediaSettings {
            video_encoder: "auto".into(),
            hw_decode: true,
            max_height: 1080,
            ffmpeg_path: String::new(),
            exiftool_path: String::new(),
        }
    }
}

impl MediaSettings {
    pub fn load(conn: &Connection) -> Result<Self> {
        let raw: Option<String> = conn
            .query_row("SELECT value FROM setting WHERE key = 'media'", [], |r| r.get(0))
            .optional()?;
        Ok(raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default())
    }

    pub fn save(&self, conn: &Connection) -> Result<()> {
        if !matches!(
            self.video_encoder.as_str(),
            "auto" | "software" | "nvenc" | "qsv" | "amf"
        ) {
            bail!("未知的编码方式：{}", self.video_encoder);
        }
        conn.execute(
            "INSERT INTO setting (key, value) VALUES ('media', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [serde_json::to_string(self)?],
        )?;
        self.apply_tool_paths();
        Ok(())
    }

    /// Tell the tool lookup about paths chosen in the settings.
    pub fn apply_tool_paths(&self) {
        let p = |s: &str| {
            let s = s.trim().trim_matches('"');
            (!s.is_empty()).then(|| std::path::PathBuf::from(s))
        };
        tools::set_override(Tool::Ffmpeg, p(&self.ffmpeg_path));
        tools::set_override(Tool::ExifTool, p(&self.exiftool_path));
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VideoInfo {
    pub codec: String,
    pub pix_fmt: String,
    pub width: u32,
    pub height: u32,
    /// PQ or HLG transfer: needs tone mapping when converted to ordinary H.264.
    pub hdr: bool,
    pub interlaced: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Probe {
    pub duration_s: Option<f64>,
    pub video: Option<VideoInfo>,
    /// A second picture track: 360° cameras store one per lens.
    pub video2: Option<VideoInfo>,
    pub audio_codec: Option<String>,
}

/// Split on ", " outside of parentheses.
fn top_level_fields(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    let b = s.as_bytes();
    for (i, c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b',' if depth <= 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

fn parse_duration(s: &str) -> Option<f64> {
    let mut it = s.trim().split(':');
    let (h, m, sec) = (it.next()?, it.next()?, it.next()?);
    Some(h.parse::<f64>().ok()? * 3600.0 + m.parse::<f64>().ok()? * 60.0 + sec.parse::<f64>().ok()?)
}

/// Read what `ffmpeg -i <file>` prints about the streams.
pub fn parse_probe(text: &str) -> Probe {
    let mut p = Probe::default();
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("Duration:") {
            p.duration_s = p
                .duration_s
                .or_else(|| parse_duration(rest.split(',').next().unwrap_or("")));
            continue;
        }
        if !t.starts_with("Stream #") {
            continue;
        }
        if let Some((_, v)) = t.split_once(": Video: ") {
            // Cover art and embedded thumbnails are not the film.
            if p.video2.is_some() || t.contains("(attached pic)") {
                continue;
            }
            let f = top_level_fields(v);
            let codec = f[0].split_whitespace().next().unwrap_or("").to_string();
            let pix = f.get(1).copied().unwrap_or("");
            let (pix_fmt, color) = match pix.split_once('(') {
                Some((a, b)) => (a.trim(), b),
                None => (pix, ""),
            };
            let (mut w, mut h) = (0, 0);
            for field in &f[1..] {
                let dims = field.split_whitespace().next().unwrap_or("");
                if let Some((a, b)) = dims.split_once('x') {
                    if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                        (w, h) = (a, b);
                        break;
                    }
                }
            }
            let info = VideoInfo {
                codec,
                pix_fmt: pix_fmt.to_string(),
                width: w,
                height: h,
                hdr: color.contains("smpte2084") || color.contains("arib-std-b67"),
                interlaced: color.contains("top first")
                    || color.contains("bottom first")
                    || color.contains("top coded first")
                    || color.contains("bottom coded first"),
            };
            *(if p.video.is_none() { &mut p.video } else { &mut p.video2 }) = Some(info);
        } else if let Some((_, a)) = t.split_once(": Audio: ") {
            if p.audio_codec.is_none() {
                p.audio_codec = a
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .next()
                    .map(|s| s.to_string());
            }
        }
    }
    p
}

pub fn probe(path: &Path) -> Result<Probe> {
    let exe = tools::ffmpeg().context("没有找到 FFmpeg，无法转码视频")?;
    let out = tools::quiet_command(&exe)
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .with_context(|| format!("无法启动 {}", exe.display()))?;
    let text = String::from_utf8_lossy(&out.stderr);
    let p = parse_probe(&text);
    if p.video.is_none() {
        let why = text
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && !l.starts_with("At least one output"))
            .unwrap_or("没有视频画面");
        bail!("FFmpeg 读不了这个文件：{why}");
    }
    Ok(p)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The browser can play the file itself.
    Direct,
    /// Keep the video stream, repack into MP4 (audio converted if needed).
    Remux,
    /// Re-encode to H.264.
    Transcode,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Direct => "direct",
            Mode::Remux => "copy",
            Mode::Transcode => "h264",
        }
    }
}

const BROWSER_CONTAINERS: &[&str] = &["mp4", "m4v", "mov", "webm"];
const BROWSER_AUDIO: &[&str] = &["aac", "mp3", "opus", "vorbis", "flac"];

fn browser_video(v: &VideoInfo) -> bool {
    let eight = matches!(v.pix_fmt.as_str(), "yuv420p" | "yuvj420p");
    let ten = v.pix_fmt == "yuv420p10le";
    !v.interlaced
        && match v.codec.as_str() {
            "h264" => eight,
            "hevc" | "vp9" | "av1" => eight || ten,
            "vp8" => eight,
            _ => false,
        }
}

pub fn choose_mode(ext: &str, p: &Probe, force: bool) -> Mode {
    let Some(v) = &p.video else { return Mode::Transcode };
    if force || !browser_video(v) {
        return Mode::Transcode;
    }
    let audio_ok = p.audio_codec.as_deref().is_none_or(|a| BROWSER_AUDIO.contains(&a));
    if audio_ok && BROWSER_CONTAINERS.contains(&ext) {
        return Mode::Direct;
    }
    // WebM codecs do not belong in MP4 for every browser; H.264 and HEVC do.
    if matches!(v.codec.as_str(), "h264" | "hevc") {
        Mode::Remux
    } else {
        Mode::Transcode
    }
}

/// A quick guess from ExifTool's tags (already cached for the detail panel), without starting
/// FFmpeg: can a browser probably play this file as it is? None = cannot tell.
pub fn guess_playable(ext: &str, meta: &Value) -> Option<bool> {
    if !BROWSER_CONTAINERS.contains(&ext) {
        return Some(false);
    }
    let obj = meta.as_object()?;
    let tag = |name: &str| {
        obj.iter()
            .find(|(k, _)| k.rsplit(':').next() == Some(name))
            .and_then(|(_, v)| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
    };
    let video = tag("CompressorID")
        .or_else(|| tag("VideoCodecID"))
        .or_else(|| tag("VideoCodec"))?;
    let video_ok = [
        "avc1", "avc3", "hvc1", "hev1", "dvh1", "dvhe", "vp09", "vp08", "av01", "v_vp9", "v_vp8", "v_av1",
    ]
    .iter()
    .any(|c| video.starts_with(c));
    let audio_ok = match tag("AudioFormat").or_else(|| tag("AudioCodecID")) {
        None => true,
        Some(a) => ["mp4a", ".mp3", "opus", "flac", "a_opus", "a_vorbis"]
            .iter()
            .any(|c| a.starts_with(c)),
    };
    Some(video_ok && audio_ok)
}

/// H.264 encoders to try, best first, for the chosen setting. Hardware ones are only listed when
/// a test encode works on this machine.
pub fn encoder_candidates(setting: &str, info: &FfmpegInfo, works: &dyn Fn(&str) -> bool) -> Vec<String> {
    let has = |e: &str| info.encoders.iter().any(|x| x == e);
    let hw: &[&str] = match setting {
        "software" => &[],
        "nvenc" => &["h264_nvenc"],
        "qsv" => &["h264_qsv"],
        "amf" => &["h264_amf"],
        _ => &["h264_nvenc", "h264_qsv", "h264_amf"],
    };
    let mut out: Vec<String> = hw
        .iter()
        .filter(|e| has(e) && works(e))
        .map(|e| e.to_string())
        .collect();
    out.extend(
        ["libx264", "h264_mf", "libopenh264"]
            .iter()
            .filter(|e| has(e))
            .map(|e| e.to_string()),
    );
    out
}

fn encoder_args(encoder: &str) -> Vec<&'static str> {
    match encoder {
        "h264_nvenc" => vec![
            "-preset", "p5", "-rc", "vbr", "-cq", "23", "-b:v", "0", "-maxrate", "25M", "-bufsize", "50M",
        ],
        "h264_qsv" => vec!["-preset", "medium", "-global_quality", "23"],
        "h264_amf" => vec!["-quality", "balanced", "-rc", "cqp", "-qp_i", "22", "-qp_p", "24"],
        "libx264" => vec!["-preset", "veryfast", "-crf", "21"],
        _ => vec!["-b:v", "8M"],
    }
}

/// The filter chain for a re-encode: deinterlace, limit the size, tone-map HDR, 8-bit 4:2:0.
pub fn video_filter(v: &VideoInfo, max_height: u32, info: &FfmpegInfo) -> String {
    let has = |f: &str| info.filters.iter().any(|x| x == f);
    let mut chain: Vec<String> = Vec::new();
    if v.interlaced {
        if has("bwdif") {
            chain.push("bwdif=mode=send_frame".into());
        } else if has("yadif") {
            chain.push("yadif".into());
        }
    }
    // Limit the short side (so portrait clips keep their detail) and keep both sides even.
    let cap = if max_height == 0 {
        4320
    } else {
        max_height.clamp(240, 4320)
    };
    chain.push(format!(
        "scale=w='if(gt(iw,ih),-2,trunc(min({cap},iw)/2)*2)':h='if(gt(iw,ih),trunc(min({cap},ih)/2)*2,-2)'"
    ));
    if v.hdr && has("zscale") && has("tonemap") {
        chain.push(
            "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv"
                .into(),
        );
    }
    chain.push("format=yuv420p".into());
    chain.join(",")
}

/// Where the two lens pictures of a 360° video are.
#[derive(Debug, Clone, PartialEq)]
pub enum Lenses {
    /// Two tracks of one file (Insta360 X4 and later).
    Tracks,
    /// The other lens is in a file of its own (ONE X to X3 at 5.7K).
    File(std::path::PathBuf),
}

/// The two lens pictures side by side, the layout the viewer expects. The size limit for ordinary
/// videos does not apply: only a small part of the sphere is on the screen at a time. 4096 wide is
/// the most that H.264 encoders on graphics cards take.
fn lenses_filter(l: &Lenses, p: &Probe) -> String {
    let second = match l {
        Lenses::Tracks => "0:v:1",
        Lenses::File(_) => "1:v:0",
    };
    let side = p.video.as_ref().map_or(2048, |v| v.height.clamp(480, 2048) / 2 * 2);
    format!("[0:v:0]scale={side}:{side}[a];[{second}]scale={side}:{side}[b];[a][b]hstack=shortest=1,format=yuv420p[v]")
}

/// Like [`stream_args`], for a 360° video whose lenses are recorded separately.
pub fn lenses_args(
    input: &Path,
    lenses: &Lenses,
    p: &Probe,
    encoder: &str,
    hw_decode: bool,
    info: &FfmpegInfo,
) -> Vec<OsString> {
    let mut a = stream_args(input, p, Mode::Transcode, encoder, hw_decode, 0, info);
    let at = |a: &[OsString], s: &str| a.iter().position(|x| x == s).unwrap_or(a.len());
    // -vf and its value become a graph over both pictures.
    let vf = at(&a, "-vf");
    a[vf] = "-filter_complex".into();
    a[vf + 1] = lenses_filter(lenses, p).into();
    let map = at(&a, "-map");
    a[map + 1] = "[v]".into();
    if let Lenses::File(second) = lenses {
        let mut extra: Vec<OsString> = Vec::new();
        if hw_decode && !info.hwaccels.is_empty() {
            extra.extend(["-hwaccel".into(), "auto".into()]);
        }
        extra.extend(["-i".into(), second.as_os_str().to_owned()]);
        a.splice(map..map, extra);
    }
    a
}

/// Arguments (after the program name) that write a fragmented MP4 to stdout and progress
/// lines (`out_time_us=…`) to stderr.
pub fn stream_args(
    input: &Path,
    p: &Probe,
    mode: Mode,
    encoder: &str,
    hw_decode: bool,
    max_height: u32,
    info: &FfmpegInfo,
) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |s: &[&str]| a.extend(s.iter().map(OsString::from));
    push(&[
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-nostats",
        "-progress",
        "pipe:2",
    ]);
    if mode == Mode::Transcode && hw_decode && !info.hwaccels.is_empty() {
        // Falls back to software decoding by itself when the card cannot handle the stream.
        push(&["-hwaccel", "auto"]);
    }
    push(&["-i"]);
    a.push(input.as_os_str().to_owned());
    let mut push = |s: &[&str]| a.extend(s.iter().map(OsString::from));
    push(&["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn", "-map_metadata", "-1"]);
    let v = p.video.clone().unwrap_or_default();
    match mode {
        Mode::Transcode => {
            let vf = video_filter(&v, max_height, info);
            push(&["-vf", &vf, "-c:v", encoder]);
            push(&encoder_args(encoder));
            push(&["-g", "60"]);
            if v.hdr {
                push(&[
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "bt709",
                    "-colorspace",
                    "bt709",
                ]);
            }
        }
        _ => {
            push(&["-c:v", "copy"]);
            if v.codec == "hevc" {
                // Safari and Chrome only accept HEVC in MP4 under this tag.
                push(&["-tag:v", "hvc1"]);
            }
        }
    }
    let audio_copy = mode != Mode::Transcode && matches!(p.audio_codec.as_deref(), Some("aac" | "mp3"));
    if audio_copy {
        push(&["-c:a", "copy"]);
    } else {
        push(&["-c:a", "aac", "-b:a", "160k", "-ac", "2"]);
    }
    push(&[
        "-movflags",
        "+frag_keyframe+empty_moov+default_base_moof",
        "-f",
        "mp4",
        "pipe:1",
    ]);
    a
}

/// Arguments that repack a finished fragmented MP4 into an ordinary one that can be seeked.
pub fn faststart_args(fragmented: &Path, out: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"]
        .iter()
        .map(OsString::from)
        .collect();
    a.push(fragmented.as_os_str().to_owned());
    a.extend(
        ["-map", "0", "-c", "copy", "-movflags", "+faststart", "-f", "mp4"]
            .iter()
            .map(OsString::from),
    );
    a.push(out.as_os_str().to_owned());
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    const IPHONE: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'IMG_0001.MOV':
  Duration: 00:01:02.50, start: 0.000000, bitrate: 5129 kb/s
  Stream #0:0[0x1](und): Video: hevc (Main 10) (hvc1 / 0x31637668), yuv420p10le(tv, bt2020nc/bt2020/arib-std-b67, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 5040 kb/s, 30 fps, 30 tbr, 15360 tbn (default)
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, mono, fltp, 68 kb/s (default)
At least one output file must be specified";

    const SONY: &str = "  Duration: 00:00:10.01, start: 0.000000, bitrate: 50000 kb/s
  Stream #0:0(und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709), 3840x2160, 60000 kb/s, 25 fps
  Stream #0:1(und): Audio: pcm_s16be (twos / 0x736F7774), 48000 Hz, stereo, s16, 1536 kb/s";

    const AVCHD: &str = "  Duration: 00:00:07.00, start: 1.0, bitrate: 17000 kb/s
  Stream #0:0[0x1011]: Video: h264 (High) (HDMV / 0x564D4448), yuv420p(top first), 1920x1080 [SAR 1:1 DAR 16:9], 25 fps, 50 tbr
  Stream #0:1[0x1100]: Audio: ac3 (AC-3 / 0x332D4341), 48000 Hz, stereo, fltp, 256 kb/s";

    const PRORES: &str = "  Duration: N/A, start: 0.000000, bitrate: N/A
  Stream #0:0: Video: mjpeg (Baseline), yuvj420p(pc, bt470bg/unknown/unknown), 160x120, 90k tbr (attached pic)
  Stream #0:1: Video: prores (HQ) (apch / 0x68637061), yuv422p10le(bt709), 1920x1080, 180000 kb/s, 24 fps";

    #[test]
    fn probes() {
        let p = parse_probe(IPHONE);
        assert_eq!(p.duration_s, Some(62.5));
        let v = p.video.clone().unwrap();
        assert_eq!(
            (v.codec.as_str(), v.pix_fmt.as_str(), v.width, v.height),
            ("hevc", "yuv420p10le", 1920, 1080)
        );
        assert!(v.hdr && !v.interlaced);
        assert_eq!(p.audio_codec.as_deref(), Some("aac"));
        assert_eq!(choose_mode("mov", &p, false), Mode::Direct);
        assert_eq!(choose_mode("mov", &p, true), Mode::Transcode);
        assert_eq!(choose_mode("mkv", &p, false), Mode::Remux);

        // H.264 with PCM sound: keep the picture, convert the sound.
        let p = parse_probe(SONY);
        assert_eq!(p.audio_codec.as_deref(), Some("pcm_s16be"));
        assert_eq!(choose_mode("mp4", &p, false), Mode::Remux);

        let p = parse_probe(AVCHD);
        assert!(p.video.as_ref().unwrap().interlaced);
        assert_eq!(choose_mode("mts", &p, false), Mode::Transcode);

        let p = parse_probe(PRORES);
        assert_eq!(p.duration_s, None);
        assert_eq!(p.video.as_ref().unwrap().codec, "prores");
        assert_eq!(choose_mode("mov", &p, false), Mode::Transcode);
    }

    #[test]
    fn guesses_from_exiftool_tags() {
        let iphone = serde_json::json!({"Track1:CompressorID": "hvc1", "Track2:AudioFormat": "mp4a"});
        assert_eq!(guess_playable("mov", &iphone), Some(true));
        let sony = serde_json::json!({"Track1:CompressorID": "avc1", "Track2:AudioFormat": "twos"});
        assert_eq!(guess_playable("mp4", &sony), Some(false));
        let prores = serde_json::json!({"Track1:CompressorID": "apch"});
        assert_eq!(guess_playable("mov", &prores), Some(false));
        assert_eq!(guess_playable("avi", &serde_json::json!({})), Some(false));
        assert_eq!(guess_playable("mp4", &serde_json::json!({})), None);
    }

    #[test]
    fn encoders_and_filters() {
        let info = FfmpegInfo {
            encoders: vec!["h264_nvenc".into(), "h264_qsv".into(), "libx264".into()],
            filters: vec!["zscale".into(), "tonemap".into(), "bwdif".into()],
            hwaccels: vec!["cuda".into()],
            ..Default::default()
        };
        let only_nv = |e: &str| e == "h264_nvenc";
        assert_eq!(
            encoder_candidates("auto", &info, &only_nv),
            vec!["h264_nvenc", "libx264"]
        );
        assert_eq!(encoder_candidates("software", &info, &only_nv), vec!["libx264"]);
        assert_eq!(encoder_candidates("qsv", &info, &only_nv), vec!["libx264"]);

        let p = parse_probe(IPHONE);
        let vf = video_filter(p.video.as_ref().unwrap(), 1080, &info);
        assert!(vf.contains("tonemap") && vf.ends_with("format=yuv420p"), "{vf}");
        let args: Vec<String> = stream_args(
            Path::new("in.mov"),
            &p,
            Mode::Transcode,
            "h264_nvenc",
            true,
            1080,
            &info,
        )
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
        let joined = args.join(" ");
        assert!(joined.contains("-hwaccel auto -i in.mov"), "{joined}");
        assert!(
            joined.contains("-c:v h264_nvenc") && joined.ends_with("-f mp4 pipe:1"),
            "{joined}"
        );
        let pano = |l: &Lenses| {
            lenses_args(Path::new("00.insv"), l, &p, "libx264", false, &info)
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let two = pano(&Lenses::File("10.insv".into()));
        assert!(two.contains("-i 00.insv -i 10.insv -map [v] -map 0:a:0?"), "{two}");
        assert!(
            two.contains("-filter_complex [0:v:0]scale=1080:1080[a];[1:v:0]"),
            "{two}"
        );
        assert!(pano(&Lenses::Tracks).contains("-i 00.insv -map [v]"));
        let copy: Vec<String> = stream_args(Path::new("in.mkv"), &p, Mode::Remux, "", true, 1080, &info)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let joined = copy.join(" ");
        assert!(
            joined.contains("-c:v copy -tag:v hvc1 -c:a copy") && !joined.contains("-hwaccel"),
            "{joined}"
        );
    }
}
