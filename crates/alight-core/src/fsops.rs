//! Low-level file moves used only by `ops`. Never overwrites an existing file.

use std::io;
use std::path::Path;

/// Copy `src` to a new file `tmp` (which must not exist), flush it to disk, give it the source's
/// modification time, then read it back and compare BLAKE3 hashes. Returns the hash.
/// On any failure the partial `tmp` is removed (it is our own file, never a user file).
pub fn copy_verified(src: &Path, tmp: &Path) -> io::Result<String> {
    use std::io::{Read, Write};
    let res = (|| {
        let mut r = std::fs::File::open(src)?;
        let modified = r.metadata()?.modified()?;
        let mut w = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
        let mut h = blake3::Hasher::new();
        let mut buf = vec![0u8; 4 << 20];
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            w.write_all(&buf[..n])?;
        }
        w.sync_all()?;
        w.set_modified(modified)?;
        drop(w);
        let written = hash_file(tmp)?;
        let expected = h.finalize().to_hex().to_string();
        if written != expected {
            return Err(io::Error::other("copy verification failed: hashes differ"));
        }
        Ok(expected)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    res
}

pub fn hash_file(path: &Path) -> io::Result<String> {
    let mut h = blake3::Hasher::new();
    h.update_reader(std::fs::File::open(path)?)?;
    Ok(h.finalize().to_hex().to_string())
}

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
