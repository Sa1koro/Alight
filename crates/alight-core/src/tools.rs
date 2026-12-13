//! Locating external tools (ExifTool, FFmpeg) and finding out what they can do.
//!
//! Lookup order: environment variable, path chosen in the settings, `tools/` next to the
//! executable, PATH, then the usual install locations on Windows (a server started before
//! `winget install` finished does not see the new PATH entry).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tool {
    ExifTool,
    Ffmpeg,
}

impl Tool {
    fn env(self) -> &'static str {
        match self {
            Tool::ExifTool => "ALIGHT_EXIFTOOL",
            Tool::Ffmpeg => "ALIGHT_FFMPEG",
        }
    }
    fn base(self) -> &'static str {
        match self {
            Tool::ExifTool => "exiftool",
            Tool::Ffmpeg => "ffmpeg",
        }
    }
}

struct State {
    overrides: HashMap<Tool, PathBuf>,
    /// Result of the last search and when it was made.
    found: HashMap<Tool, (Option<PathBuf>, Instant)>,
    ffmpeg_info: Option<FfmpegInfo>,
    /// Encoder name -> whether a tiny test encode worked.
    encoder_ok: HashMap<String, bool>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = g.get_or_insert_with(|| State {
        overrides: HashMap::new(),
        found: HashMap::new(),
        ffmpeg_info: None,
        encoder_ok: HashMap::new(),
    });
    f(st)
}

/// Use (or stop using) a path chosen in the settings.
pub fn set_override(tool: Tool, path: Option<PathBuf>) {
    with_state(|st| {
        match path {
            Some(p) => st.overrides.insert(tool, p),
            None => st.overrides.remove(&tool),
        };
        st.found.remove(&tool);
        if tool == Tool::Ffmpeg {
            st.ffmpeg_info = None;
            st.encoder_ok.clear();
        }
    });
}

/// Forget cached search results (after the user installed something).
pub fn refresh() {
    with_state(|st| {
        st.found.clear();
        st.ffmpeg_info = None;
        st.encoder_ok.clear();
    });
}

fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

/// A settings value may name the program itself or the folder it is in.
fn resolve_override(p: &Path, tool: Tool) -> Option<PathBuf> {
    if p.is_file() {
        return Some(p.to_path_buf());
    }
    let name = exe_name(tool.base());
    [p.join(&name), p.join("bin").join(&name)]
        .into_iter()
        .find(|c| c.is_file())
}

fn search(tool: Tool, over: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(tool.env()) {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(p) = over.and_then(|p| resolve_override(p, tool)) {
        return Some(p);
    }
    let name = exe_name(tool.base());
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for cand in [
                dir.join("tools").join(&name),
                dir.join("tools").join("bin").join(&name),
                dir.join(&name),
            ] {
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        if let Some(p) = std::env::split_paths(&path)
            .map(|d| d.join(&name))
            .find(|p| p.is_file())
        {
            return Some(p);
        }
    }
    known_locations(tool, &name)
}

/// Where winget, scoop, chocolatey and manual installs usually put the tools on Windows.
fn known_locations(tool: Tool, name: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(local) = env("LOCALAPPDATA") {
        dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
        // Portable winget packages: Packages/<Publisher.Name_source>/[<version folder>/][bin/]<exe>
        let prefixes: &[&str] = match tool {
            Tool::Ffmpeg => &["gyan.ffmpeg", "btbn.ffmpeg"],
            Tool::ExifTool => &["oliverbetz.exiftool"],
        };
        let packages = local.join("Microsoft").join("WinGet").join("Packages");
        if let Ok(rd) = std::fs::read_dir(&packages) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if !prefixes.iter().any(|p| n.starts_with(p)) {
                    continue;
                }
                let base = e.path();
                dirs.push(base.clone());
                dirs.push(base.join("bin"));
                if let Ok(inner) = std::fs::read_dir(&base) {
                    for i in inner.flatten().filter(|i| i.path().is_dir()) {
                        dirs.push(i.path());
                        dirs.push(i.path().join("bin"));
                    }
                }
            }
        }
        if tool == Tool::ExifTool {
            dirs.push(local.join("Programs").join("ExifTool"));
        }
    }
    if let Some(home) = env("USERPROFILE") {
        dirs.push(home.join("scoop").join("shims"));
    }
    if let Some(pd) = env("ProgramData") {
        dirs.push(pd.join("chocolatey").join("bin"));
    }
    for k in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = env(k) {
            match tool {
                Tool::Ffmpeg => dirs.push(pf.join("ffmpeg").join("bin")),
                Tool::ExifTool => dirs.push(pf.join("ExifTool")),
            }
        }
    }
    if tool == Tool::Ffmpeg {
        dirs.push(PathBuf::from(r"C:\ffmpeg\bin"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

pub fn find(tool: Tool) -> Option<PathBuf> {
    let (cached, over) = with_state(|st| (st.found.get(&tool).cloned(), st.overrides.get(&tool).cloned()));
    match cached {
        Some((Some(p), _)) if p.is_file() => return Some(p),
        // Do not walk PATH for every thumbnail while a tool is missing.
        Some((None, at)) if at.elapsed() < Duration::from_secs(15) => return None,
        _ => {}
    }
    let found = search(tool, over.as_deref());
    with_state(|st| st.found.insert(tool, (found.clone(), Instant::now())));
    found
}

pub fn exiftool() -> Option<PathBuf> {
    find(Tool::ExifTool)
}

pub fn ffmpeg() -> Option<PathBuf> {
    find(Tool::Ffmpeg)
}

/// Hide console windows of helper processes on Windows.
pub fn quiet_command(program: &std::path::Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run_text(exe: &Path, args: &[&str]) -> Option<String> {
    let out = quiet_command(exe).args(args).stdin(Stdio::null()).output().ok()?;
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    Some(s)
}

// ---------- FFmpeg capabilities ----------

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct FfmpegInfo {
    pub path: String,
    /// "8.0.1", "N-121951-g…" (nightly) or "2025-11-20-git-…".
    pub version: String,
    pub major: Option<u32>,
    pub minor: Option<u32>,
    /// Can put the tiles of an iPhone HEIC together (7.1 and newer).
    pub heif_tiles: bool,
    pub hwaccels: Vec<String>,
    /// H.264 encoders this build has (not yet proven to work on this machine).
    pub encoders: Vec<String>,
    pub filters: Vec<String>,
}

const ENCODERS: &[&str] = &[
    "h264_nvenc",
    "h264_qsv",
    "h264_amf",
    "libx264",
    "h264_mf",
    "libopenh264",
];
const FILTERS: &[&str] = &["zscale", "tonemap", "bwdif", "yadif"];

/// (version text, major, minor) from the first line of `ffmpeg -version`.
pub fn parse_ffmpeg_version(text: &str) -> (String, Option<u32>, Option<u32>) {
    let ver = text
        .lines()
        .find_map(|l| l.strip_prefix("ffmpeg version "))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or("")
        .to_string();
    let core = ver.trim_start_matches('n');
    let mut parts = core.split(|c: char| !c.is_ascii_digit());
    let major = parts.next().and_then(|p| p.parse::<u32>().ok());
    let minor = parts.next().and_then(|p| p.parse::<u32>().ok());
    // "2025-11-20-git-…" is a dated snapshot, "N-…" a nightly: neither is a release number.
    let release = !ver.starts_with("N-") && major.is_some_and(|m| m < 1000);
    if release {
        (ver, major, minor)
    } else {
        (ver, None, None)
    }
}

fn heif_tiles_supported(version: &str, major: Option<u32>, minor: Option<u32>) -> bool {
    match (major, minor) {
        (Some(ma), mi) => ma > 7 || (ma == 7 && mi.unwrap_or(0) >= 1),
        // Snapshots: anything built since late 2024 has it.
        _ => {
            let year = version.get(..4).and_then(|y| y.parse::<u32>().ok());
            version.starts_with("N-") || year.is_some_and(|y| y >= 2025)
        }
    }
}

/// Second column of the `-encoders` / `-filters` tables.
fn listed(table: &str, wanted: &[&str]) -> Vec<String> {
    let names: std::collections::HashSet<&str> = table.lines().filter_map(|l| l.split_whitespace().nth(1)).collect();
    wanted
        .iter()
        .filter(|w| names.contains(**w))
        .map(|w| w.to_string())
        .collect()
}

pub fn ffmpeg_info() -> Option<FfmpegInfo> {
    let exe = ffmpeg()?;
    let path = exe.display().to_string();
    if let Some(info) = with_state(|st| st.ffmpeg_info.clone()).filter(|i| i.path == path) {
        return Some(info);
    }
    let (version, major, minor) = parse_ffmpeg_version(&run_text(&exe, &["-hide_banner", "-version"])?);
    let hwaccels = run_text(&exe, &["-hide_banner", "-hwaccels"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains(':') && !l.contains(' '))
        .map(String::from)
        .collect();
    let info = FfmpegInfo {
        heif_tiles: heif_tiles_supported(&version, major, minor),
        path,
        version,
        major,
        minor,
        hwaccels,
        encoders: listed(
            &run_text(&exe, &["-hide_banner", "-encoders"]).unwrap_or_default(),
            ENCODERS,
        ),
        filters: listed(
            &run_text(&exe, &["-hide_banner", "-filters"]).unwrap_or_default(),
            FILTERS,
        ),
    };
    with_state(|st| st.ffmpeg_info = Some(info.clone()));
    Some(info)
}

/// Whether an encoder really works here (driver present, GPU supports it): a tiny test encode.
pub fn encoder_works(name: &str) -> bool {
    if let Some(ok) = with_state(|st| st.encoder_ok.get(name).copied()) {
        return ok;
    }
    let Some(exe) = ffmpeg() else { return false };
    let ok = quiet_command(&exe)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg("color=c=black:s=320x240:r=10:d=0.5")
        .args(["-pix_fmt", "yuv420p", "-c:v", name, "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    with_state(|st| st.encoder_ok.insert(name.to_string(), ok));
    ok
}

pub fn exiftool_version() -> Option<String> {
    let exe = exiftool()?;
    let out = quiet_command(&exe).arg("-ver").stdin(Stdio::null()).output().ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_versions() {
        let v = |s: &str| {
            let (ver, ma, mi) =
                parse_ffmpeg_version(&format!("ffmpeg version {s} Copyright (c) 2000-2025\nbuilt with gcc"));
            (ma, mi, heif_tiles_supported(&ver, ma, mi))
        };
        assert_eq!(v("8.0.1-essentials_build-www.gyan.dev"), (Some(8), Some(0), true));
        assert_eq!(v("7.1.1-full_build-www.gyan.dev"), (Some(7), Some(1), true));
        assert_eq!(v("n7.0.2"), (Some(7), Some(0), false));
        assert_eq!(v("6.1.1-3ubuntu5"), (Some(6), Some(1), false));
        assert_eq!(v("N-121951-g7c17b08ad0-20251130"), (None, None, true));
        assert_eq!(
            v("2025-11-20-git-1a2b3c4d5e-full_build-www.gyan.dev"),
            (None, None, true)
        );
        assert_eq!(
            v("2023-05-04-git-4006c71d19-full_build-www.gyan.dev"),
            (None, None, false)
        );
    }

    #[test]
    fn encoder_table() {
        let t = "Encoders:\n V....D libx264              libx264 H.264\n V....D h264_nvenc           NVIDIA NVENC H.264 encoder\n A....D aac  AAC";
        assert_eq!(listed(t, ENCODERS), vec!["h264_nvenc", "libx264"]);
    }
}
