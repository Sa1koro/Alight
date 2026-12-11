//! End-to-end checks of the only code path that changes media folders.

use std::path::{Path, PathBuf};

use alight_core::Library;

fn png(path: &Path, rgb: [u8; 3]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(8, 8, image::Rgb(rgb)).save(path).unwrap();
}

struct Fixture {
    _tmp: tempfile::TempDir,
    media: PathBuf,
    lib: Library,
}

fn setup() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let media = tmp.path().join("media");
    png(&media.join("a/dup.png"), [255, 0, 0]);
    png(&media.join("b/dup.png"), [255, 0, 0]);
    png(&media.join("a/solo.png"), [0, 255, 0]);
    std::fs::write(media.join("a/solo.png.json"), br#"{"title":"solo"}"#).unwrap();
    std::fs::create_dir_all(media.join("sorted")).unwrap();
    png(&media.join("sorted/solo.png"), [0, 0, 255]);
    let lib = Library::open(&tmp.path().join("lib")).unwrap();
    lib.add_root(&media).unwrap();
    assert!(lib.progress.try_start());
    lib.run_pipeline().unwrap();
    lib.progress.finish();
    Fixture { _tmp: tmp, media, lib }
}

fn file_id(lib: &Library, rel_suffix: &str) -> i64 {
    let c = lib.conn().unwrap();
    c.query_row(
        "SELECT id FROM file WHERE rel_path LIKE '%' || ?1 AND state = 'present'",
        [rel_suffix],
        |r| r.get(0),
    )
    .unwrap()
}

fn asset_of(lib: &Library, file: i64) -> i64 {
    lib.conn()
        .unwrap()
        .query_row("SELECT asset_id FROM file WHERE id = ?1", [file], |r| r.get(0))
        .unwrap()
}

#[test]
fn quarantine_keeps_a_copy_and_undoes() {
    let f = setup();
    let a = file_id(&f.lib, "a/dup.png");
    let b = file_id(&f.lib, "b/dup.png");

    // Selecting every copy is refused: one must stay.
    let both = f.lib.plan_quarantine(&[a, b], true, None).unwrap();
    assert!(both.items.is_empty());
    assert_eq!(both.problems.len(), 2);

    let plan = f.lib.plan_quarantine(&[b], true, None).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert!(f.media.join("b/dup.png").exists(), "planning must not touch the disk");

    let done = f.lib.execute_op(plan.id).unwrap();
    assert_eq!(done.status, "done");
    assert!(!f.media.join("b/dup.png").exists());
    let q = f.media.join(format!(".alight-quarantine/{}/b/dup.png", plan.id));
    assert!(q.exists());
    assert!(f
        .media
        .join(format!(".alight-quarantine/{}/manifest.json", plan.id))
        .exists());
    assert!(f.lib.execute_op(plan.id).is_err(), "an operation runs once");

    let undo = f.lib.undo_op(plan.id).unwrap();
    assert_eq!(undo.status, "done");
    assert!(f.media.join("b/dup.png").exists());
    assert!(!q.exists());
    let state: String = f
        .lib
        .conn()
        .unwrap()
        .query_row("SELECT state FROM file WHERE id = ?1", [b], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "present");
}

#[test]
fn move_takes_sidecars_renames_on_conflict_and_undoes() {
    let f = setup();
    let solo = file_id(&f.lib, "a/solo.png");
    let asset = asset_of(&f.lib, solo);
    let plan = f.lib.plan_move(&[asset], &f.media.join("sorted"), None).unwrap();
    assert_eq!(plan.items.len(), 2, "png + its json sidecar: {:?}", plan.items);
    let done = f.lib.execute_op(plan.id).unwrap();
    assert_eq!(done.status, "done", "{:?}", done.items);
    // sorted/solo.png already existed with other content: never overwritten.
    assert!(f.media.join("sorted/solo (1).png").exists());
    assert!(f.media.join("sorted/solo (1).png.json").exists());
    assert_eq!(
        image::open(f.media.join("sorted/solo.png"))
            .unwrap()
            .to_rgb8()
            .get_pixel(0, 0)
            .0,
        [0, 0, 255]
    );
    assert!(!f.media.join("a/solo.png").exists());
    assert_eq!(
        asset_of(&f.lib, solo),
        asset,
        "the asset keeps its identity (tags, faces)"
    );

    f.lib.undo_op(plan.id).unwrap();
    assert!(f.media.join("a/solo.png").exists());
    assert!(f.media.join("a/solo.png.json").exists());
    assert!(!f.media.join("sorted/solo (1).png").exists());
}

#[test]
fn changed_files_are_skipped_and_outside_targets_refused() {
    let f = setup();
    let solo = file_id(&f.lib, "a/solo.png");
    let asset = asset_of(&f.lib, solo);
    let plan = f.lib.plan_move(&[asset], &f.media.join("new/folder"), None).unwrap();
    // The user edits the photo after planning.
    std::thread::sleep(std::time::Duration::from_millis(20));
    png(&f.media.join("a/solo.png"), [1, 2, 3]);
    let done = f.lib.execute_op(plan.id).unwrap();
    assert!(f.media.join("a/solo.png").exists());
    assert!(done.items.iter().any(|i| i.status == "skipped"));
    assert_eq!(done.status, "done");

    let outside = tempfile::tempdir().unwrap();
    assert!(f.lib.plan_move(&[asset], outside.path(), None).is_err());
}
