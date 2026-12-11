//! Low-level file moves used only by `ops`. Never overwrites an existing file.

use std::io;
use std::path::Path;

/// Rename within one volume, failing if `dst` already exists.
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    imp::rename_noreplace(src, dst)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};

    fn wide(p: &Path) -> Vec<u16> {
        // Verbatim prefix lifts the 260-character limit for long library paths.
        let s = p.as_os_str();
        let mut v: Vec<u16> = if s.to_string_lossy().starts_with(r"\\") {
            s.encode_wide().collect()
        } else {
            std::ffi::OsStr::new(r"\\?\")
                .encode_wide()
                .chain(s.encode_wide())
                .collect()
        };
        v.push(0);
        v
    }

    pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
        // No MOVEFILE_REPLACE_EXISTING: fails if dst exists. No MOVEFILE_COPY_ALLOWED: fails across volumes.
        let ok = unsafe { MoveFileExW(wide(src).as_ptr(), wide(dst).as_ptr(), MOVEFILE_WRITE_THROUGH) };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
        // link() fails with EEXIST atomically, then drop the old name.
        std::fs::hard_link(src, dst)?;
        std::fs::remove_file(src)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.jpg");
        let b = d.path().join("b.jpg");
        std::fs::write(&a, b"A").unwrap();
        std::fs::write(&b, b"B").unwrap();
        assert!(rename_noreplace(&a, &b).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), b"B");
        assert!(a.exists());
        let c = d.path().join("c.jpg");
        rename_noreplace(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(std::fs::read(&c).unwrap(), b"A");
    }
}
