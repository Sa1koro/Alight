//! Low-level file moves used only by `ops`. Never overwrites an existing file.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use crate::volume;

/// Only the file created by this attempt is eligible for cleanup. A name on its
/// own is not proof of ownership, in particular after an interrupted copy.
pub(crate) struct StagedCopy<'a> {
    path: &'a Path,
    disk_id: Option<String>,
    pub hash: String,
}

impl StagedCopy<'_> {
    fn owns_file(&self) -> bool {
        let Some(expected) = &self.disk_id else { return false };
        std::fs::symlink_metadata(self.path)
            .is_ok_and(|md| md.is_file() && volume::file_id(self.path, &md).as_ref() == Some(expected))
    }

    pub fn publish(mut self, dst: &Path) -> io::Result<()> {
        if !self.owns_file() {
            return Err(io::Error::other("无法确认临时副本的文件标识"));
        }
        rename_noreplace(self.path, dst)?;
        self.disk_id = None;
        Ok(())
    }
}

impl Drop for StagedCopy<'_> {
    fn drop(&mut self) {
        if self.owns_file() {
            let _ = std::fs::remove_file(self.path);
        }
    }
}

/// Copy `src` to a new file `tmp` (which must not exist), flush it to disk, give it the source's
/// modification time, then read it back and compare BLAKE3 hashes. Returns the hash.
pub fn copy_verified(src: &Path, tmp: &Path) -> io::Result<String> {
    let mut staged = stage_copy(src, tmp)?;
    staged.disk_id = None;
    Ok(std::mem::take(&mut staged.hash))
}

pub(crate) fn stage_copy<'a>(src: &Path, tmp: &'a Path) -> io::Result<StagedCopy<'a>> {
    stage_copy_journaled(src, tmp, |_| Ok(()))
}

/// Like `stage_copy`; `created` receives the new file's disk ID before any data is written,
/// so the caller can journal it. If it fails, the empty file is removed again.
pub(crate) fn stage_copy_journaled<'a>(
    src: &Path,
    tmp: &'a Path,
    created: impl FnOnce(Option<&str>) -> io::Result<()>,
) -> io::Result<StagedCopy<'a>> {
    let mut r = File::open(src)?;
    let modified = r.metadata()?.modified()?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
    }
    let file = options.open(tmp)?;
    let mut staged = StagedCopy {
        path: tmp,
        disk_id: volume::file_id(tmp, &file.metadata()?),
        hash: String::new(),
    };
    created(staged.disk_id.as_deref())?;
    // Drop the write handle before the cleanup guard, also on an early error.
    let mut w = file;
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
    w.rewind()?;
    let mut written = blake3::Hasher::new();
    written.update_reader(w)?;
    let expected = h.finalize();
    if written.finalize() != expected {
        return Err(io::Error::other("copy verification failed: hashes differ"));
    }
    staged.hash = expected.to_hex().to_string();
    Ok(staged)
}

pub fn hash_file(path: &Path) -> io::Result<String> {
    let mut h = blake3::Hasher::new();
    h.update_reader(std::fs::File::open(path)?)?;
    Ok(h.finalize().to_hex().to_string())
}

pub(crate) fn matches_hash(path: &Path, size: i64, expected: &str) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|md| md.is_file() && md.len() as i64 == size && !volume::is_cloud_placeholder(&md))
        && hash_file(path).is_ok_and(|hash| hash == expected)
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
    fn only_the_staged_file_can_be_published_or_cleaned_up() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("source.png");
        let tmp = d.path().join("copy.alight-partial");
        let dst = d.path().join("target.png");
        std::fs::write(&src, b"source").unwrap();
        drop(stage_copy(&src, &tmp).unwrap());
        assert!(!tmp.exists());
        let staged = stage_copy(&src, &tmp).unwrap();
        std::fs::rename(&tmp, d.path().join("moved")).unwrap();
        std::fs::write(&tmp, b"replacement").unwrap();
        assert!(staged.publish(&dst).is_err());
        assert_eq!(std::fs::read(&tmp).unwrap(), b"replacement");
        assert!(!dst.exists());
    }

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
