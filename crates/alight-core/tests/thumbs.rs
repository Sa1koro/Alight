//! Thumbnails come back on their own after they were lost or thrown away.

use std::path::{Path, PathBuf};

use alight_core::Library;

fn png(path: &Path, rgb: [u8; 3]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(8, 8, image::Rgb(rgb)).save(path).unwrap();
}

struct Fixture {
    _tmp: tempfile::TempDir,
    lib: Library,
}

fn setup() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let media = tmp.path().join("media");
    for (i, name) in ["a.png", "b.png", "c.png"].iter().enumerate() {
        png(&media.join(name), [i as u8 * 80, 10, 200]);
    }
    let lib = Library::open(&tmp.path().join("lib")).unwrap();
    lib.add_root(&media).unwrap();
    assert!(lib.progress.try_start());
    lib.run_pipeline().unwrap();
    lib.progress.finish();
    Fixture { _tmp: tmp, lib }
}

fn thumb_files(lib: &Library) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = walkdir::WalkDir::new(lib.cache_dir.join("thumbs"))
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect();
    out.sort();
    out
}

fn count(lib: &Library, status: &str) -> i64 {
    lib.conn()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM asset WHERE thumb_status = ?1", [status], |r| {
            r.get(0)
        })
        .unwrap()
}

fn pass(lib: &Library) {
    assert!(lib.progress.try_start());
    lib.run_thumbnails().unwrap();
    lib.progress.finish();
}

#[test]
fn files_deleted_by_hand_are_noticed_and_made_again() {
    let f = setup();
    let files = thumb_files(&f.lib);
    assert_eq!(files.len(), 3);
    assert_eq!(count(&f.lib, "ok"), 3);
    assert!(!f.lib.thumb_retry_wanted());
    assert_eq!(f.lib.mark_missing_thumbs().unwrap(), 0, "nothing is missing");

    // One file goes, then the whole folder.
    std::fs::remove_file(&files[0]).unwrap();
    let epoch = f.lib.thumb_epoch();
    assert_eq!(f.lib.mark_missing_thumbs().unwrap(), 1);
    assert_eq!(count(&f.lib, "pending"), 1);
    assert!(f.lib.thumb_retry_wanted());
    assert!(
        f.lib.thumb_epoch() > epoch,
        "clients are told their cached pictures may be old"
    );
    pass(&f.lib);
    assert_eq!(thumb_files(&f.lib).len(), 3);
    assert!(!f.lib.thumb_retry_wanted(), "the request is settled");

    std::fs::remove_dir_all(f.lib.cache_dir.join("thumbs")).unwrap();
    // A plain rescan notices too, without anybody asking.
    assert!(f.lib.progress.try_start());
    f.lib.run_pipeline().unwrap();
    f.lib.progress.finish();
    assert_eq!(thumb_files(&f.lib).len(), 3);
    assert_eq!(count(&f.lib, "ok"), 3);
}

#[test]
fn cleared_cache_and_rebuild_make_everything_again() {
    let f = setup();
    let before = thumb_files(&f.lib);

    // What the settings page does: delete the folder, then tell the library.
    std::fs::remove_dir_all(f.lib.cache_dir.join("thumbs")).unwrap();
    assert_eq!(f.lib.thumbs_cleared().unwrap(), 3);
    assert!(f.lib.thumb_retry_wanted());
    pass(&f.lib);
    assert_eq!(thumb_files(&f.lib), before);
    assert_eq!(count(&f.lib, "ok"), 3);

    // Rebuild: the old files stay until replaced, the large previews go.
    let preview = f.lib.cache_dir.join("previews/00/1.jpg");
    std::fs::create_dir_all(preview.parent().unwrap()).unwrap();
    std::fs::write(&preview, b"old preview").unwrap();
    std::fs::write(&before[0], b"an old, wrong thumbnail").unwrap();
    let epoch = f.lib.thumb_epoch();
    assert_eq!(f.lib.rebuild_thumbs().unwrap(), 3);
    assert_eq!(thumb_files(&f.lib).len(), 3, "nothing is deleted up front");
    assert!(!preview.exists());
    assert!(f.lib.thumb_epoch() > epoch);
    pass(&f.lib);
    assert_eq!(count(&f.lib, "ok"), 3);
    assert_ne!(std::fs::read(&before[0]).unwrap(), b"an old, wrong thumbnail");
    assert!(!f.lib.thumb_retry_wanted());
}

#[test]
fn a_cancelled_pass_is_picked_up_later() {
    let f = setup();
    f.lib.rebuild_thumbs().unwrap();
    assert!(f.lib.progress.try_start());
    f.lib.progress.request_cancel();
    f.lib.run_thumbnails().unwrap();
    f.lib.progress.finish();
    assert_eq!(count(&f.lib, "pending"), 3);
    assert!(f.lib.thumb_retry_wanted(), "still asked for: the next start continues");
    pass(&f.lib);
    assert_eq!(count(&f.lib, "ok"), 3);
    assert!(!f.lib.thumb_retry_wanted());
}

#[test]
fn another_ffmpeg_redoes_what_depends_on_it() {
    // Needs some FFmpeg to be installed; which one does not matter.
    let Some(info) = alight_core::tools::ffmpeg_info() else {
        return;
    };
    let f = setup();
    let c = f.lib.conn().unwrap();
    // First check: nothing here depends on FFmpeg, the version is only written down.
    assert_eq!(f.lib.decoder_check().unwrap(), 0);
    let seen: String = c
        .query_row("SELECT value FROM setting WHERE key = 'thumb_decoder'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(seen, info.version);

    // Pretend one picture is a HEIC made with an older FFmpeg and another one had failed.
    c.execute_batch(
        "UPDATE setting SET value = '7.0.2-old' WHERE key = 'thumb_decoder';
         UPDATE file SET media_class = 'image_special' WHERE id = (SELECT primary_file_id FROM asset WHERE id = 1);
         UPDATE asset SET thumb_status = 'failed', thumb_error = 'x' WHERE id = 2;",
    )
    .unwrap();
    assert_eq!(f.lib.decoder_check().unwrap(), 2);
    assert_eq!(count(&f.lib, "pending"), 2);
    assert_eq!(count(&f.lib, "ok"), 1, "ordinary pictures are left alone");
    assert!(f.lib.thumb_retry_wanted());
    assert_eq!(f.lib.decoder_check().unwrap(), 0, "only once per FFmpeg");
}

#[test]
fn a_request_made_during_a_pass_is_not_lost() {
    let f = setup();
    f.lib.rebuild_thumbs().unwrap();
    let c = f.lib.conn().unwrap();
    let first: String = c
        .query_row("SELECT value FROM setting WHERE key = 'thumb_retry'", [], |r| r.get(0))
        .unwrap();
    // Somebody asks again (as if during the pass): the stored value changes, so a pass that
    // began with the first value does not take this request back.
    f.lib.rebuild_thumbs().unwrap();
    let second: String = c
        .query_row("SELECT value FROM setting WHERE key = 'thumb_retry'", [], |r| r.get(0))
        .unwrap();
    assert_ne!(first, second);
    let taken = c
        .execute("DELETE FROM setting WHERE key = 'thumb_retry' AND value = ?1", [&first])
        .unwrap();
    assert_eq!(taken, 0);
    assert!(f.lib.thumb_retry_wanted());
}

#[test]
fn thumbnails_left_waiting_by_an_older_version_are_resumed() {
    let f = setup();
    assert!(!f.lib.resume_waiting_thumbs().unwrap(), "nothing is waiting");

    // What the older "clear cache" left behind: files gone, rows waiting, no request stored.
    std::fs::remove_dir_all(f.lib.cache_dir.join("thumbs")).unwrap();
    let c = f.lib.conn().unwrap();
    c.execute("UPDATE asset SET thumb_status = 'pending'", []).unwrap();
    assert!(!f.lib.thumb_retry_wanted());
    assert_eq!(
        f.lib.mark_missing_thumbs().unwrap(),
        0,
        "not what the missing-file check looks for"
    );

    // While files still wait for their metadata (a scan stopped early), leave it to that scan.
    // That only holds where ExifTool is installed: without it the metadata waits for good and
    // is no reason to hold thumbnails back. The test machine may or may not have ExifTool.
    if alight_core::tools::exiftool().is_some() {
        c.execute("UPDATE file SET meta_status = 'pending' WHERE id = 1", [])
            .unwrap();
        assert!(!f.lib.resume_waiting_thumbs().unwrap());
        assert!(!f.lib.thumb_retry_wanted());
        c.execute("UPDATE file SET meta_status = 'ok' WHERE id = 1", [])
            .unwrap();
    }

    assert!(f.lib.resume_waiting_thumbs().unwrap());
    assert!(f.lib.thumb_retry_wanted());
    pass(&f.lib);
    assert_eq!(thumb_files(&f.lib).len(), 3);
    assert!(!f.lib.thumb_retry_wanted());
    assert!(!f.lib.resume_waiting_thumbs().unwrap());
}
