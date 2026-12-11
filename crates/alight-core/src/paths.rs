//! Relative paths are stored with '/' separators so the database is portable
//! between drive letters and operating systems.

use std::path::{Path, PathBuf};

pub fn to_rel(mount: &Path, full: &Path) -> Option<String> {
    let rel = full.strip_prefix(mount).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(parts.join("/"))
}

pub fn join(mount: &Path, rel: &str) -> PathBuf {
    let mut p = mount.to_path_buf();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

pub fn parent_rel(rel: &str) -> &str {
    match rel.rfind('/') {
        Some(i) => &rel[..i],
        None => "",
    }
}

pub fn split_name(name: &str) -> (String, String) {
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_lowercase(), name[i + 1..].to_lowercase()),
        _ => (name.to_lowercase(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_roundtrip() {
        let mount = Path::new("/mnt/e");
        let full = Path::new("/mnt/e/手机备份/2019/IMG_1.HEIC");
        let rel = to_rel(mount, full).unwrap();
        assert_eq!(rel, "手机备份/2019/IMG_1.HEIC");
        assert_eq!(join(mount, &rel), full);
        assert_eq!(parent_rel(&rel), "手机备份/2019");
        assert_eq!(split_name("IMG_1.HEIC"), ("img_1".into(), "heic".into()));
        assert_eq!(split_name("IMG_1.JPG.json"), ("img_1.jpg".into(), "json".into()));
        assert_eq!(split_name(".hidden"), (".hidden".into(), "".into()));
    }
}
