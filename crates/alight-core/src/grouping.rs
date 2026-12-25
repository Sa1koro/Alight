//! Stage 3: turn the files of one folder into assets.
//!
//! One asset is what the timeline shows. It can be made of several files:
//! RAW + JPG, an iPhone Live Photo (HEIC + MOV), an Insta360 shot
//! (INSV + LRV, or INSP + DNG), plus XMP / AAE / Takeout JSON sidecars.

use std::collections::HashMap;
use std::hash::Hash;

use once_cell::sync::Lazy;
use regex::Regex;

use crate::media::MediaClass;

/// Longest clip that still counts as the motion part of a Live Photo
/// when no ContentIdentifier is available to prove the pairing.
const LIVE_MAX_MS: i64 = 6_000;

#[derive(Debug, Clone, Default)]
pub struct FileRow {
    pub id: i64,
    pub name: String,
    pub stem_lower: String,
    pub ext: String,
    pub class: Option<MediaClass>,
    pub duration_ms: Option<i64>,
    pub content_identifier: Option<String>,
    pub motion_photo: bool,
    /// Spherical picture or video in the usual 2:1 projection.
    pub equirect: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub kind: &'static str,
    pub primary: i64,
    pub members: Vec<(i64, &'static str)>,
}

fn class(f: &FileRow) -> MediaClass {
    f.class.unwrap_or(MediaClass::Other)
}

fn insta_key(stem: &str) -> Option<String> {
    static RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:img|vid|lrv)_(\d{8}_\d{6})_\d{2}_(\d{3})$").unwrap());
    let c = RE.captures(stem)?;
    Some(format!("{}_{}", &c[1], &c[2]))
}

/// Keep first-seen order while grouping indices in a single pass.
fn buckets<K: Eq + Hash>(entries: impl Iterator<Item = (K, usize)>) -> Vec<Vec<usize>> {
    let mut slots = HashMap::new();
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (key, i) in entries {
        let slot = slots.entry(key).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        out[*slot].push(i);
    }
    out
}

pub fn group_dir(files: &[FileRow]) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut used = vec![false; files.len()];
    let by_id: HashMap<_, _> = files.iter().map(|f| (f.id, f)).collect();

    // 1. Insta360 shots share a timestamp + sequence across IMG_/VID_/LRV_ names.
    let insta = files
        .iter()
        .enumerate()
        .filter(|(_, f)| class(f) != MediaClass::Sidecar)
        .filter_map(|(i, f)| Some((insta_key(&f.stem_lower)?, i)));
    for idxs in buckets(insta) {
        let has_insta = idxs.iter().any(|&i| {
            matches!(
                class(&files[i]),
                MediaClass::InstaPhoto | MediaClass::InstaVideo | MediaClass::InstaProxy
            )
        });
        if !has_insta {
            continue;
        }
        let rank = |i: usize| match class(&files[i]) {
            MediaClass::InstaPhoto => 0,
            MediaClass::Image => 1,
            MediaClass::InstaVideo => 2,
            MediaClass::Video => 3,
            MediaClass::Raw => 4,
            _ => 5,
        };
        let primary = *idxs.iter().min_by_key(|&&i| (rank(i), &files[i].name)).unwrap();
        let members = idxs
            .iter()
            .map(|&i| {
                let role = if i == primary {
                    "primary"
                } else {
                    match class(&files[i]) {
                        MediaClass::InstaProxy => "proxy",
                        MediaClass::Raw => "raw",
                        _ => "member",
                    }
                };
                used[i] = true;
                (files[i].id, role)
            })
            .collect();
        groups.push(Group {
            kind: "pano360",
            primary: files[primary].id,
            members,
        });
    }

    // 2. Everything else pairs by file stem inside the folder.
    let by_stem = files
        .iter()
        .enumerate()
        .filter(|(i, f)| !used[*i] && class(f) != MediaClass::Sidecar)
        .map(|(i, f)| (f.stem_lower.as_str(), i));
    for idxs in buckets(by_stem) {
        let pick = |c: &dyn Fn(MediaClass) -> bool| -> Vec<usize> {
            idxs.iter().copied().filter(|&i| c(class(&files[i]))).collect()
        };
        let images = pick(&|c| matches!(c, MediaClass::Image | MediaClass::ImageSpecial | MediaClass::InstaPhoto));
        let raws = pick(&|c| c == MediaClass::Raw);
        let videos = pick(&|c| c.is_motion());
        let others = pick(&|c| matches!(c, MediaClass::Audio | MediaClass::Other));

        let mut still: Option<Group> = None;
        if images.len() <= 1 && raws.len() <= 1 && !(images.is_empty() && raws.is_empty()) {
            let primary = images.first().or(raws.first()).copied().unwrap();
            let mut members = vec![(files[primary].id, "primary")];
            if let (Some(_), Some(&r)) = (images.first(), raws.first()) {
                members.push((files[r].id, "raw"));
            }
            let kind = if files[primary].motion_photo { "live" } else { "photo" };
            still = Some(Group {
                kind,
                primary: files[primary].id,
                members,
            });
        } else {
            for &i in images.iter().chain(raws.iter()) {
                let kind = if files[i].motion_photo { "live" } else { "photo" };
                groups.push(Group {
                    kind,
                    primary: files[i].id,
                    members: vec![(files[i].id, "primary")],
                });
            }
        }

        let mut videos_left = videos.clone();
        if let (Some(g), [v]) = (still.as_mut(), videos.as_slice()) {
            let p = by_id[&g.primary];
            let vf = &files[*v];
            let same_id = matches!((&p.content_identifier, &vf.content_identifier), (Some(a), Some(b)) if a == b);
            let short = vf.duration_ms.map(|d| d <= LIVE_MAX_MS).unwrap_or(false);
            if same_id || short {
                g.kind = "live";
                g.members.push((vf.id, "live_video"));
                videos_left.clear();
            }
        }
        if let Some(g) = still {
            groups.push(g);
        }
        for i in videos_left {
            groups.push(Group {
                kind: "video",
                primary: files[i].id,
                members: vec![(files[i].id, "primary")],
            });
        }
        for i in others {
            let kind = if class(&files[i]) == MediaClass::Audio {
                "audio"
            } else {
                "other"
            };
            groups.push(Group {
                kind,
                primary: files[i].id,
                members: vec![(files[i].id, "primary")],
            });
        }
    }

    // Spheres exported by a stitching program are ordinary JPG / MP4 files.
    for g in &mut groups {
        if matches!(g.kind, "photo" | "video") && by_id[&g.primary].equirect {
            g.kind = "pano360";
        }
    }

    // 3. Sidecars: IMG_1.xmp / IMG_1.aae match by stem; IMG_1.JPG.json / IMG_1.JPG.xmp match by full name.
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut by_stem_group: HashMap<&str, usize> = HashMap::new();
    for (gi, g) in groups.iter().enumerate() {
        for (fid, _) in &g.members {
            let f = by_id[fid];
            by_name.insert(f.name.to_lowercase(), gi);
            by_stem_group.entry(f.stem_lower.as_str()).or_insert(gi);
        }
    }
    for f in files.iter().filter(|f| class(f) == MediaClass::Sidecar) {
        let target = by_name
            .get(&f.stem_lower)
            .or_else(|| by_stem_group.get(f.stem_lower.as_str()));
        if let Some(&gi) = target {
            groups[gi].members.push((f.id, "sidecar"));
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::classify;
    use crate::paths::split_name;

    fn rows(names: &[(&str, Option<i64>, Option<&str>)]) -> Vec<FileRow> {
        names
            .iter()
            .enumerate()
            .map(|(i, (n, dur, cid))| {
                let (stem, ext) = split_name(n);
                FileRow {
                    id: i as i64 + 1,
                    name: n.to_string(),
                    class: Some(classify(&ext)),
                    stem_lower: stem,
                    ext,
                    duration_ms: *dur,
                    content_identifier: cid.map(|s| s.to_string()),
                    ..Default::default()
                }
            })
            .collect()
    }

    fn find<'a>(gs: &'a [Group], id: i64) -> &'a Group {
        gs.iter().find(|g| g.members.iter().any(|(f, _)| *f == id)).unwrap()
    }

    #[test]
    fn live_photo_raw_and_sidecars() {
        let f = rows(&[
            ("IMG_0001.HEIC", None, Some("ABC")),
            ("IMG_0001.MOV", Some(2900), Some("ABC")),
            ("IMG_0001.AAE", None, None),
            ("DSC_0002.NEF", None, None),
            ("DSC_0002.JPG", None, None),
            ("DSC_0002.JPG.json", None, None),
            ("IMG_0003.JPG", None, None),
            ("IMG_0003.MOV", Some(45_000), None),
        ]);
        let g = group_dir(&f);
        let live = find(&g, 1);
        assert_eq!(live.kind, "live");
        assert_eq!(live.primary, 1);
        assert!(live.members.contains(&(2, "live_video")));
        assert!(live.members.contains(&(3, "sidecar")));

        let raw = find(&g, 4);
        assert_eq!(raw.primary, 5, "JPG is displayed, RAW kept alongside");
        assert!(raw.members.contains(&(4, "raw")));
        assert!(raw.members.contains(&(6, "sidecar")));

        // A 45 s clip with the same stem is a separate video, not a Live Photo.
        assert_eq!(find(&g, 7).kind, "photo");
        assert_eq!(find(&g, 8).kind, "video");
        assert_eq!(g.len(), 4);
    }

    #[test]
    fn insta360_shot() {
        let f = rows(&[
            ("VID_20230101_120000_00_001.insv", Some(10_000), None),
            ("LRV_20230101_120000_01_001.lrv", Some(10_000), None),
            ("IMG_20230101_130000_00_002.insp", None, None),
            ("IMG_20230101_130000_00_002.dng", None, None),
        ]);
        let g = group_dir(&f);
        assert_eq!(g.len(), 2);
        let v = find(&g, 1);
        assert_eq!(v.kind, "pano360");
        assert_eq!(v.primary, 1);
        assert!(v.members.contains(&(2, "proxy")));
        let p = find(&g, 3);
        assert_eq!(p.primary, 3);
        assert!(p.members.contains(&(4, "raw")));
    }

    #[test]
    fn exported_spheres() {
        let mut f = rows(&[
            ("sphere.jpg", None, None),
            ("sphere.dng", None, None),
            ("flat.jpg", None, None),
        ]);
        f[0].equirect = true;
        let g = group_dir(&f);
        assert_eq!((find(&g, 1).kind, find(&g, 3).kind), ("pano360", "photo"));
    }

    #[test]
    fn same_stem_different_images_stay_apart() {
        let f = rows(&[("a.jpg", None, None), ("a.png", None, None)]);
        assert_eq!(group_dir(&f).len(), 2);
    }

    #[test]
    fn large_directory_matches_sidecars_and_clips_by_sparse_file_ids() {
        let mut files = Vec::new();
        for n in 1..=2_000 {
            for (ext, offset) in [("jpg", 1), ("mov", 3), ("jpg.json", 7)] {
                let name = format!("IMG_{n:04}.{ext}");
                let (stem_lower, ext) = split_name(&name);
                files.push(FileRow {
                    id: n * 10 + offset,
                    name,
                    stem_lower,
                    class: Some(classify(&ext)),
                    duration_ms: (ext == "mov").then_some(2_000),
                    ext,
                    ..Default::default()
                });
            }
        }
        files.reverse();
        let groups = group_dir(&files);
        assert_eq!(groups.len(), 2_000);
        for g in groups {
            assert_eq!(g.kind, "live");
            assert_eq!(
                g.members,
                [
                    (g.primary, "primary"),
                    (g.primary + 2, "live_video"),
                    (g.primary + 6, "sidecar")
                ]
            );
        }
    }
}
