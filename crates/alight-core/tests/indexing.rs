//! Rescans and cache reads against an isolated, synthetic library.

use std::fs;
use std::path::PathBuf;

use alight_core::{ai, thumbs, Library};
use rusqlite::params;

struct Fixture {
    lib: Library,
    media: PathBuf,
    temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let media = temp.path().join("media");
        fs::create_dir(&media).unwrap();
        let lib = Library::open(&temp.path().join("library")).unwrap();
        lib.add_root(&media).unwrap();
        Self { lib, media, temp }
    }

    fn photo(&self, name: &str, width: u32, color: [u8; 3]) {
        image::RgbImage::from_pixel(width, width, image::Rgb(color))
            .save(self.media.join(name))
            .unwrap();
    }

    fn scan(&self) {
        assert!(self.lib.progress.try_start());
        self.lib.run_pipeline().unwrap();
        self.lib.progress.finish();
    }

    fn asset(&self, name: &str) -> i64 {
        self.lib
            .conn()
            .unwrap()
            .query_row(
                "SELECT asset_id FROM file WHERE name = ?1 AND state = 'present'",
                [name],
                |r| r.get(0),
            )
            .unwrap()
    }
}

#[test]
fn splitting_a_pair_keeps_the_original_primary_and_repairs_legacy_scans() {
    let f = Fixture::new();
    f.photo("B.jpg", 20, [120, 0, 0]);
    fs::write(f.media.join("B.dng"), b"raw").unwrap();
    f.scan();
    let original = f.asset("B.jpg");
    assert_eq!(original, f.asset("B.dng"));
    f.lib.tag_assets(&[original], &["keep".into()], &[], "manual").unwrap();

    // The detached RAW sorts first. It must not claim the photo's ID.
    fs::rename(f.media.join("B.dng"), f.media.join("A.dng")).unwrap();
    f.scan();
    assert_eq!(f.asset("B.jpg"), original);
    assert_ne!(f.asset("A.dng"), original);
    let c = f.lib.conn().unwrap();
    assert_eq!(f.lib.asset_tags(&c, original).unwrap()[0].name, "keep");
    assert_eq!(
        f.lib
            .plan_move(&[original], &f.media.join("target"), None)
            .unwrap()
            .items
            .len(),
        1
    );

    // Mimic the double-primary rows left by an earlier version. No file changes on this pass.
    c.execute(
        "UPDATE file SET asset_id = ?1, role = 'primary', meta_status = 'ok'",
        [original],
    )
    .unwrap();
    f.scan();
    assert_eq!(f.asset("B.jpg"), original);
    let raw = f.asset("A.dng");
    assert_ne!(raw, original);
    let valid: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM file f JOIN asset a ON a.id = f.asset_id
         WHERE f.role = 'primary' AND a.primary_file_id = f.id",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(valid, 2);
    f.scan();
    assert_eq!(f.asset("A.dng"), raw);
}

#[test]
fn merging_and_separating_files_across_folders_preserves_user_edits() {
    let f = Fixture::new();
    fs::create_dir(f.media.join("A")).unwrap();
    fs::create_dir(f.media.join("B")).unwrap();
    f.photo("B/shot.png", 16, [255, 0, 0]);
    fs::write(f.media.join("A/shot.dng"), b"raw").unwrap();
    f.scan();
    let photo = f.asset("shot.png");
    let raw = f.asset("shot.dng");
    assert_ne!(photo, raw);
    let c = f.lib.conn().unwrap();
    c.execute("UPDATE asset SET notes = 'camera', rating = 2 WHERE id = ?1", [photo])
        .unwrap();
    c.execute(
        "UPDATE asset SET notes = 'original', favorite = 1, rating = 5 WHERE id = ?1",
        [raw],
    )
    .unwrap();
    f.lib
        .tag_assets(&[photo, raw], &["shared".into()], &[], "manual")
        .unwrap();
    f.lib.tag_assets(&[raw], &["extra".into()], &[], "manual").unwrap();
    let album = f.lib.create_album("photos").unwrap();
    f.lib.album_assets(album, &[raw], &[]).unwrap();
    ai::ensure_schema(&c).unwrap();
    let story = ai::create_story(
        &c,
        &ai::NewStory {
            title: "story".into(),
            note: String::new(),
            purpose: "free".into(),
            platforms: vec![],
            asset_ids: vec![photo, raw],
            captions: [(photo, "one".into()), (raw, "two".into())].into(),
        },
    )
    .unwrap();

    fs::rename(f.media.join("A/shot.dng"), f.media.join("B/shot.dng")).unwrap();
    f.scan();
    assert_eq!(f.asset("shot.png"), photo);
    assert_eq!(f.asset("shot.dng"), photo);
    let annotations: (String, bool, i64) = c
        .query_row(
            "SELECT notes, favorite, rating FROM asset WHERE id = ?1",
            [photo],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(annotations, ("camera\n\noriginal".into(), true, 5));
    assert_eq!(f.lib.asset_tags(&c, photo).unwrap().len(), 2);
    assert_eq!(f.lib.albums().unwrap()[0].cover, Some(photo));
    let caption: String = c
        .query_row(
            "SELECT caption FROM ai_story_asset WHERE story_id = ?1 AND asset_id = ?2",
            params![story, photo],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(caption, "one\n\ntwo");

    // Split again, this time into different folders, with the RAW folder processed first.
    fs::rename(f.media.join("B/shot.dng"), f.media.join("A/shot.dng")).unwrap();
    f.scan();
    assert_eq!(f.asset("shot.png"), photo);
    assert_ne!(f.asset("shot.dng"), photo);
    assert_eq!(f.lib.asset_tags(&c, photo).unwrap().len(), 2);
}

#[test]
fn an_unreadable_root_keeps_its_last_good_scan_until_it_returns() {
    let f = Fixture::new();
    f.photo("keep.png", 8, [1, 2, 3]);
    f.photo("gone.png", 8, [4, 5, 6]);
    f.scan();
    let id = f.asset("keep.png");
    let c = f.lib.conn().unwrap();
    c.execute("UPDATE library_root SET last_scan_at = 'previous'", [])
        .unwrap();
    let other = f.temp.path().join("unavailable");
    fs::rename(&f.media, &other).unwrap();
    f.scan();
    assert_eq!(f.asset("keep.png"), id);
    assert!(f.lib.progress.snapshot().last_error.is_some());
    let last: String = c
        .query_row("SELECT last_scan_at FROM library_root", [], |r| r.get(0))
        .unwrap();
    assert_eq!(last, "previous");
    fs::rename(other.join("gone.png"), f.temp.path().join("gone.png")).unwrap();
    fs::rename(other, &f.media).unwrap();
    f.scan();
    assert_eq!(f.asset("keep.png"), id);
    let missing: String = c
        .query_row("SELECT name FROM file WHERE state = 'missing'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(missing, "gone.png");
}

#[test]
fn ai_attachments_follow_edits_and_ignore_obsolete_or_unavailable_files() {
    let f = Fixture::new();
    f.photo("shot.bmp", 32, [255, 0, 0]);
    f.scan();
    let id = f.asset("shot.bmp");
    let legacy = thumbs::cache_path(&f.lib.cache_dir, "ai1024", id);
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, b"obsolete").unwrap();
    let preview = || f.lib.ai_image(id, 1024).unwrap();
    let red = preview().unwrap();
    assert_ne!(red, legacy);
    assert!(image::open(&red).unwrap().to_rgb8().get_pixel(0, 0)[0] > 240);
    assert_eq!(preview().unwrap(), red);

    // Editors can preserve both file size and modification time.
    let path = f.media.join("shot.bmp");
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    f.photo("shot.bmp", 32, [0, 0, 255]);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    f.scan();
    let blue = preview().unwrap();
    assert_ne!(blue, red);
    assert!(image::open(&blue).unwrap().to_rgb8().get_pixel(0, 0)[2] > 240);
    // Older renders of the asset do not pile up in the cache.
    assert!(!red.exists() && !legacy.exists());

    let c = f.lib.conn().unwrap();
    c.execute("UPDATE file SET cloud = 1", []).unwrap();
    assert!(preview().is_none());
    c.execute("UPDATE file SET cloud = 0, state = 'quarantined'", [])
        .unwrap();
    assert!(preview().is_none());
    f.lib.remove_root(f.lib.roots().unwrap()[0].id).unwrap();
    assert!(preview().is_none());
}

#[test]
fn corrected_time_and_place_survive_rescans_and_can_be_taken_back() {
    use alight_core::edits::{of_asset, PlaceEdit, TimeEdit};
    let f = Fixture::new();
    f.photo("IMG_20200105_080000.jpg", 20, [10, 20, 30]);
    f.photo("IMG_20200105_090000.jpg", 20, [30, 20, 10]);
    f.scan();
    let (a, b) = (f.asset("IMG_20200105_080000.jpg"), f.asset("IMG_20200105_090000.jpg"));
    let c = f.lib.conn().unwrap();
    type Row = (String, String, Option<f64>);
    let row = |id: i64| -> Row {
        c.query_row(
            "SELECT taken_at_local, date_source, latitude FROM asset WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    let bytes = fs::read(f.media.join("IMG_20200105_080000.jpg")).unwrap();
    let west_lake = PlaceEdit::Set {
        lat: 30.2467,
        lon: 120.1485,
    };

    let n = f
        .lib
        .edit_assets(&[a, b], Some(&TimeEdit::Shift(-3600)), Some(&west_lake));
    assert_eq!(n.unwrap(), 2);
    let want: Row = ("2020-01-05T07:00:00".into(), "manual".into(), Some(30.2467));
    assert_eq!(row(a), want);
    assert_eq!(row(b).0, "2020-01-05T08:00:00");
    assert_eq!(alight_core::places::of_asset(&c, a).unwrap().unwrap().city, "杭州市");

    // A full regrouping of the folder, and a new neighbour in it, keep the corrections.
    f.photo("IMG_20200105_100000.jpg", 20, [1, 2, 3]);
    f.scan();
    assert_eq!(row(a), want);
    let kept = of_asset(&c, a).unwrap().unwrap();
    assert!(kept.time && kept.location);
    assert_eq!(kept.file_taken_local.as_deref(), Some("2020-01-05T08:00:00"));

    // The third photo has no position: the corrected one next to it is offered.
    let near = f.lib.located_around(f.asset("IMG_20200105_100000.jpg")).unwrap();
    assert_eq!((near.len(), near[0].asset_id, near[0].minutes), (1, b, -120));

    // Each part goes back on its own.
    f.lib.edit_assets(&[a], None, Some(&PlaceEdit::Remove)).unwrap();
    assert_eq!(row(a), (want.0.clone(), want.1.clone(), None));
    f.lib.edit_assets(&[a], Some(&TimeEdit::Reset), None).unwrap();
    assert_eq!(row(a), ("2020-01-05T08:00:00".into(), "filename".into(), None));
    f.lib.edit_assets(&[a], None, Some(&PlaceEdit::Reset)).unwrap();
    assert!(of_asset(&c, a).unwrap().is_none());
    f.lib
        .edit_assets(&[a], Some(&TimeEdit::Set("1958-10-01T09:30".into())), None)
        .unwrap();
    assert_eq!(row(a).0, "1958-10-01T09:30:00");

    let out_of_range = PlaceEdit::Set { lat: 95.0, lon: 0.0 };
    assert!(f.lib.edit_assets(&[a], None, Some(&out_of_range)).is_err());
    assert!(f
        .lib
        .edit_assets(&[a], Some(&TimeEdit::Set("昨天".into())), None)
        .is_err());
    assert_eq!(fs::read(f.media.join("IMG_20200105_080000.jpg")).unwrap(), bytes);
}
