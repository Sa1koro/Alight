//! Volume identity. A drive is recognised by its volume GUID on Windows, so a
//! drive letter change (E: becomes F:) does not break the library.

use std::path::{Path, PathBuf};

use anyhow::Result;

#[derive(Debug, Clone)]
pub struct VolumeInfo {
    /// Stable key: `\\?\Volume{GUID}\` on Windows, `posix:<mount>` elsewhere.
    pub key: String,
    pub label: Option<String>,
    pub serial: Option<String>,
    /// Where the volume is mounted right now (e.g. `E:\`).
    pub mount: PathBuf,
}

pub fn identify(path: &Path) -> Result<VolumeInfo> {
    imp::identify(path)
}

/// Current mount point of a volume key, or None when the drive is not connected.
pub fn locate(key: &str) -> Option<PathBuf> {
    imp::locate(key)
}

/// Stable per-volume file identity (NTFS file reference number / inode).
pub fn file_id(path: &Path, meta: &std::fs::Metadata) -> Option<String> {
    imp::file_id(path, meta)
}

/// Free bytes available to the user on the volume holding `path` (None if unknown).
pub fn free_space(path: &Path) -> Option<u64> {
    imp::free_space(path)
}

/// True for OneDrive-style cloud placeholders (and other offline files) whose data is not on this disk.
/// Reading their content would start a download, so the indexer must not open them for reading.
#[cfg(windows)]
pub fn is_cloud_placeholder(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x40000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
    meta.file_attributes()
        & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

#[cfg(not(windows))]
pub fn is_cloud_placeholder(_meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
        GetVolumePathNameW, GetVolumePathNamesForVolumeNameW, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_NO_RECALL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }
    fn from_wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..end]).to_string_lossy().into_owned()
    }

    pub fn identify(path: &Path) -> Result<VolumeInfo> {
        let p = wide(path.as_os_str());
        let mut mount = vec![0u16; 1024];
        if unsafe { GetVolumePathNameW(p.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) } == 0 {
            anyhow::bail!("GetVolumePathNameW failed for {}", path.display());
        }
        let mount_s = from_wide(&mount);
        let mount_w = wide(std::ffi::OsStr::new(&mount_s));
        let mut guid = vec![0u16; 64];
        let key = if unsafe {
            GetVolumeNameForVolumeMountPointW(mount_w.as_ptr(), guid.as_mut_ptr(), guid.len() as u32)
        } != 0
        {
            from_wide(&guid)
        } else {
            // Network shares and SUBST drives have no volume GUID.
            format!("path:{}", mount_s.to_lowercase())
        };
        let mut label = vec![0u16; 261];
        let mut fsname = vec![0u16; 261];
        let mut serial: u32 = 0;
        let (mut maxlen, mut flags) = (0u32, 0u32);
        let ok = unsafe {
            GetVolumeInformationW(
                mount_w.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                &mut serial,
                &mut maxlen,
                &mut flags,
                fsname.as_mut_ptr(),
                fsname.len() as u32,
            )
        } != 0;
        Ok(VolumeInfo {
            key,
            label: ok.then(|| from_wide(&label)).filter(|s| !s.is_empty()),
            serial: ok.then(|| format!("{:08X}", serial)),
            mount: PathBuf::from(mount_s),
        })
    }

    pub fn locate(key: &str) -> Option<PathBuf> {
        if let Some(p) = key.strip_prefix("path:") {
            let pb = PathBuf::from(p);
            return pb.exists().then_some(pb);
        }
        let k = wide(std::ffi::OsStr::new(key));
        let mut buf = vec![0u16; 1024];
        let mut needed = 0u32;
        let ok =
            unsafe { GetVolumePathNamesForVolumeNameW(k.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, &mut needed) };
        if ok == 0 {
            return None;
        }
        let first = from_wide(&buf);
        if first.is_empty() {
            None
        } else {
            Some(PathBuf::from(first))
        }
    }

    pub fn free_space(path: &Path) -> Option<u64> {
        let p = wide(path.as_os_str());
        let mut free: u64 = 0;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                p.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }

    pub fn file_id(path: &Path, _meta: &std::fs::Metadata) -> Option<String> {
        let p = wide(path.as_os_str());
        unsafe {
            let h = CreateFileW(
                p.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                // OPEN_NO_RECALL: never make OneDrive download a placeholder just to read its ID.
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_NO_RECALL,
                std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            let ok = GetFileInformationByHandle(h, &mut info);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            Some(format!("{:08x}{:08x}", info.nFileIndexHigh, info.nFileIndexLow))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    pub fn identify(path: &Path) -> Result<VolumeInfo> {
        let path = path.canonicalize()?;
        let dev = std::fs::metadata(&path)?.dev();
        let mut mount = path.clone();
        while let Some(parent) = mount.parent() {
            match std::fs::metadata(parent) {
                Ok(m) if m.dev() == dev => mount = parent.to_path_buf(),
                _ => break,
            }
        }
        Ok(VolumeInfo {
            key: format!("posix:{}", mount.display()),
            label: mount.file_name().map(|s| s.to_string_lossy().into_owned()),
            serial: Some(format!("{dev:x}")),
            mount,
        })
    }

    pub fn locate(key: &str) -> Option<PathBuf> {
        let p = PathBuf::from(key.strip_prefix("posix:")?);
        p.exists().then_some(p)
    }

    pub fn file_id(_path: &Path, meta: &std::fs::Metadata) -> Option<String> {
        Some(format!("{:x}", meta.ino()))
    }

    pub fn free_space(_path: &Path) -> Option<u64> {
        None
    }
}
