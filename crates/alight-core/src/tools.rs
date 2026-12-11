//! Locating bundled external tools (ExifTool, FFmpeg).
//!
//! Lookup order: environment variable, `tools/` next to the executable, then PATH.

use std::path::PathBuf;

fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

fn find(env: &str, base: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let name = exe_name(base);
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for cand in [dir.join("tools").join(&name), dir.join(&name)] {
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
}

pub fn exiftool() -> Option<PathBuf> {
    find("ALIGHT_EXIFTOOL", "exiftool")
}

pub fn ffmpeg() -> Option<PathBuf> {
    find("ALIGHT_FFMPEG", "ffmpeg")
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
