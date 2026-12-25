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

fn paired_photos() -> Fixture {
    let f = setup();
    for dir in ["keep", "drop"] {
        let folder = f.media.join(dir);
        png(&folder.join("pair.JPG"), [10, 20, 30]);
        std::fs::write(folder.join("pair.NEF"), [9u8; 1024]).unwrap();
        std::fs::write(folder.join("pair.xmp"), b"matching annotation").unwrap();
    }
    std::fs::write(f.media.join("drop/pair.AAE"), b"unique edit").unwrap();
    run(&f.lib);
    f
}

#[test]
fn selecting_either_duplicate_group_includes_the_whole_asset_and_sidecars() {
    let f = paired_photos();
    let jpg = file_id(&f.lib, "drop/pair.JPG");
    let raw = file_id(&f.lib, "drop/pair.NEF");
    let keep = file_id(&f.lib, "keep/pair.JPG");
    let c = f.lib.conn().unwrap();
    let groups: i64 = c
        .query_row(
            "SELECT COUNT(DISTINCT group_id) FROM dup_member WHERE file_id IN (?1, ?2)",
            [jpg, raw],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(groups, 2, "JPG and RAW can be on separate result pages");
    let plan = f.lib.plan_quarantine(&[jpg], true, None).unwrap();
    assert_eq!(plan.items.len(), 4, "{:?}", plan.problems);
    let raw_plan = f.lib.plan_quarantine(&[raw, raw], true, None).unwrap();
    assert_eq!(raw_plan.items.len(), 4);
    assert!(raw_plan.items.iter().any(|i| i.file_id == Some(jpg)));
    assert!(f
        .lib
        .plan_quarantine(&[keep, raw], true, None)
        .unwrap()
        .items
        .is_empty());
    let done = f.lib.execute_op(plan.id).unwrap();
    assert_eq!(done.status, "done", "{:?}", done.items);
    let view = f.lib.quarantine().unwrap();
    assert_eq!(view.batches[0].stacks.len(), 1);
    let stack = &view.batches[0].stacks[0];
    assert_eq!(stack.bytes, plan.total_bytes);
    assert_eq!(stack.files.len(), 4);
    assert!(stack
        .files
        .iter()
        .all(|file| plan.items.iter().any(|item| item.dst == file.path)));
    let purge = f
        .lib
        .plan_purge_stacks(&purge_all(false), std::slice::from_ref(&stack.key))
        .unwrap();
    assert_eq!(purge.items.len(), 3, "{:?}", purge.problems);
    assert!(purge.items.iter().any(|i| i.src.ends_with("pair.xmp")));
    assert!(purge.problems[0].path.ends_with("pair.AAE"));
    f.lib.execute_op_confirmed(purge.id, true).unwrap();
    let remaining = f.lib.quarantine().unwrap();
    assert_eq!(remaining.files, 1);
    assert_eq!(remaining.batches[0].stacks[0].key, stack.key);
    assert_eq!(remaining.batches[0].stacks[0].files[0].name, "pair.AAE");
}

#[test]
fn unique_or_changed_raw_keeps_the_entire_asset_in_place() {
    let f = paired_photos();
    let jpg = file_id(&f.lib, "drop/pair.JPG");
    let plan = f.lib.plan_quarantine(&[jpg], true, None).unwrap();
    let kept = f.media.join("keep/pair.NEF");
    let mtime = kept.metadata().unwrap().modified().unwrap();
    change_one_byte(&kept);
    std::fs::File::options()
        .write(true)
        .open(&kept)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let stale = f.lib.execute_op(plan.id).unwrap();
    assert_eq!(stale.status, "partial");
    assert!(stale
        .items
        .iter()
        .all(|item| item.status == "skipped" && Path::new(&item.src).exists()));
    assert!(f.lib.quarantine().unwrap().batches.is_empty());
    run(&f.lib);
    let refused = f.lib.plan_quarantine(&[jpg], true, None).unwrap();
    assert!(refused.items.is_empty());
    assert!(refused.problems.iter().any(|p| p.reason.contains("pair.NEF")));
    std::fs::rename(kept, f._tmp.path().join("outside.NEF")).unwrap();
    run(&f.lib);
    let unique = f.lib.plan_quarantine(&[jpg], true, None).unwrap();
    assert!(unique.items.is_empty());
    assert!(unique
        .problems
        .iter()
        .any(|p| p.reason.contains("pair.NEF") && p.reason.contains("一份")));
    let manual = f.lib.plan_quarantine(&[jpg], false, None).unwrap();
    assert_eq!(f.lib.execute_op(manual.id).unwrap().status, "done");
}

#[test]
fn legacy_quarantine_plans_recheck_each_kept_copy_even_without_journal_hashes() {
    let f = paired_photos();
    let photo = file_id(&f.lib, "drop/pair.JPG");
    let other = file_id(&f.lib, "b/dup.png");
    let plan = f.lib.plan_quarantine(&[photo, other], true, None).unwrap();
    assert_eq!(plan.items.len(), 5);
    f.lib
        .conn()
        .unwrap()
        .execute(
            "UPDATE operation_item SET hash = NULL WHERE operation_id = ?1",
            [plan.id],
        )
        .unwrap();
    std::fs::rename(f.media.join("keep/pair.NEF"), f._tmp.path().join("missing.NEF")).unwrap();
    let result = f.lib.execute_op(plan.id).unwrap();
    assert_eq!(result.status, "partial");
    for item in &result.items {
        if item.file_id == Some(other) {
            assert_eq!(item.status, "done");
            assert!(Path::new(&item.dst).is_file());
        } else {
            assert_eq!(item.status, "skipped");
            assert!(Path::new(&item.src).is_file());
            assert!(item.error.as_deref().unwrap().contains("pair.NEF"));
        }
    }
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

#[test]
fn undo_retries_only_files_not_yet_restored() {
    let f = setup();
    let photo = file_id(&f.lib, "a/solo.png");
    let asset = asset_of(&f.lib, photo);
    let plan = f.lib.plan_move(&[asset], &f.media.join("new"), None).unwrap();
    f.lib.execute_op(plan.id).unwrap();
    let old_path = f.media.join("a/solo.png");
    png(&old_path, [12, 34, 56]);
    let partial = f.lib.undo_op(plan.id).unwrap();
    assert_eq!(partial.status, "partial");
    assert_eq!(partial.items.iter().filter(|i| i.status == "skipped").count(), 1);
    assert!(f.media.join("a/solo.png.json").exists());
    assert!(f.lib.op_view(plan.id).unwrap().undoable);

    // A new file in the vacated sidecar path must be left alone on retry.
    let new_sidecar = f.media.join("new/solo.png.json");
    std::fs::write(&new_sidecar, b"unrelated").unwrap();
    std::fs::rename(&old_path, f.media.join("a/other.png")).unwrap();
    let retry = f.lib.undo_op(plan.id).unwrap();
    assert_eq!(retry.status, "done");
    assert_eq!(retry.items.len(), 1);
    assert_eq!(retry.items[0].file_id, Some(photo));
    assert_eq!(std::fs::read(new_sidecar).unwrap(), b"unrelated");
    assert!(old_path.is_file());
    assert_eq!(f.lib.op_view(plan.id).unwrap().status, "undone");
    assert!(f.lib.undo_op(plan.id).is_err());
}

#[test]
fn recovery_reopens_legacy_undo_that_skipped_a_file() {
    let f = setup();
    let b = file_id(&f.lib, "b/dup.png");
    let op = f.lib.plan_quarantine(&[b], true, None).unwrap();
    f.lib.execute_op(op.id).unwrap();
    let src = f.media.join("b/dup.png");
    png(&src, [1, 2, 3]);
    let undo = f.lib.undo_op(op.id).unwrap();
    assert_eq!(undo.items[0].status, "skipped");
    let c = f.lib.conn().unwrap();
    c.execute("UPDATE operation SET status='undone' WHERE id=?1", [op.id])
        .unwrap();
    c.execute("UPDATE operation SET status='done' WHERE id=?1", [undo.id])
        .unwrap();
    assert!(f.lib.recover_ops().unwrap().is_empty());
    assert!(f.lib.op_view(op.id).unwrap().undoable);
    assert_eq!(f.lib.op_view(undo.id).unwrap().status, "partial");
    std::fs::rename(&src, f.media.join("b/other.png")).unwrap();
    assert_eq!(f.lib.undo_op(op.id).unwrap().status, "done");
    assert!(src.is_file());
}

#[test]
fn missing_index_entries_reserve_names_during_move_and_do_not_break_recovery() {
    let f = setup();
    let source = file_id(&f.lib, "a/dup.png");
    let target = file_id(&f.lib, "b/dup.png");
    let target_asset = asset_of(&f.lib, target);
    f.lib
        .tag_assets(&[target_asset], &["keep".into()], &[], "manual")
        .unwrap();
    let old = f.media.join("b/dup.png");
    let outside = f._tmp.path().join("outside.png");
    std::fs::rename(&old, &outside).unwrap();
    run(&f.lib);
    let plan = f
        .lib
        .plan_move(&[asset_of(&f.lib, source)], &f.media.join("b"), None)
        .unwrap();
    assert!(plan.items[0].dst.ends_with("dup (1).png"));
    assert_eq!(f.lib.execute_op(plan.id).unwrap().status, "done");
    assert!(f.media.join("b/dup (1).png").is_file());
    f.lib.undo_op(plan.id).unwrap();

    // Recreate the pre-fix crash window: disk rename committed, index update
    // rolled back after the old missing row hit UNIQUE(volume_id, rel_path).
    let interrupted = f
        .lib
        .plan_move(&[asset_of(&f.lib, source)], &f.media.join("b"), None)
        .unwrap();
    let c = f.lib.conn().unwrap();
    c.execute("UPDATE operation SET status='running' WHERE id=?1", [interrupted.id])
        .unwrap();
    c.execute(
        "UPDATE operation_item SET status='in_progress', dst_rel=(SELECT rel_path FROM file WHERE id=?2)
         WHERE operation_id=?1",
        [interrupted.id, target],
    )
    .unwrap();
    std::fs::rename(f.media.join("a/dup.png"), &old).unwrap();
    assert_eq!(f.lib.recover_ops().unwrap(), vec![interrupted.id]);
    assert!(f.lib.recover_ops().unwrap().is_empty());
    assert_eq!(f.lib.op_view(interrupted.id).unwrap().status, "done");
    assert_eq!(file_id(&f.lib, "b/dup.png"), source);
    std::fs::rename(outside, f.media.join("b/restored.png")).unwrap();
    run(&f.lib);
    assert_eq!(file_id(&f.lib, "b/restored.png"), target);
    assert_eq!(asset_of(&f.lib, target), target_asset);
    assert_eq!(f.lib.asset_tags(&c, target_asset).unwrap()[0].name, "keep");
}

#[test]
fn explorer_move_keeps_tags() {
    let t = tempfile::tempdir().unwrap();
    let media = t.path().join("media");
    std::fs::create_dir_all(media.join("a")).unwrap();
    std::fs::create_dir_all(media.join("b")).unwrap();
    std::fs::write(media.join("a/x.jpg"), b"not really a jpeg").unwrap();
    let lib = alight_core::Library::open(&t.path().join("lib")).unwrap();
    lib.add_root(&media).unwrap();
    run(&lib);
    let c = lib.conn().unwrap();
    let asset: i64 = c.query_row("SELECT asset_id FROM file", [], |r| r.get(0)).unwrap();
    lib.tag_assets(&[asset], &["keep".into()], &[], "manual").unwrap();

    std::fs::rename(media.join("a/x.jpg"), media.join("b/y.jpg")).unwrap();
    run(&lib);
    let (n, rel, state): (i64, String, String) = c
        .query_row("SELECT COUNT(*), MAX(rel_path), MAX(state) FROM file", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!(n, 1);
    assert!(rel.ends_with("b/y.jpg"), "{rel}");
    assert_eq!(state, "present");
    let tagged: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM asset_tag x JOIN file f ON f.asset_id = x.asset_id WHERE f.state = 'present'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tagged, 1);
}

fn run(lib: &Library) {
    assert!(lib.progress.try_start());
    lib.run_pipeline().unwrap();
    lib.progress.finish();
}

struct CrossDrive {
    _tmp: tempfile::TempDir,
    _other: tempfile::TempDir,
    a: PathBuf,
    b: PathBuf,
    lib: Library,
}

fn cross_drive(with_sidecar: bool) -> CrossDrive {
    let t = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let other = tempfile::tempdir_in("/dev/shm")
        .or_else(|_| tempfile::tempdir())
        .unwrap();
    #[cfg(windows)]
    let other = tempfile::tempdir().unwrap();
    let a = t.path().join("a");
    let b = other.path().join("b");
    png(&a.join("trip/p.png"), [1, 2, 3]);
    if with_sidecar {
        std::fs::write(a.join("trip/p.png.json"), br#"{"title":"p"}"#).unwrap();
    }
    std::fs::create_dir_all(b.join("sorted")).unwrap();
    let lib = Library::open(&t.path().join("lib")).unwrap();
    lib.add_root(&a).unwrap();
    // A real second filesystem when available. Single-volume CI runners use
    // the supported path-based volume mapping for the source in this test DB.
    if alight_core::volume::identify(&a).unwrap().key == alight_core::volume::identify(&b).unwrap().key {
        let scheme = if cfg!(windows) { "path" } else { "posix" };
        let conn = lib.conn().unwrap();
        conn.execute(
            "UPDATE volume SET volume_key = ?1",
            [format!("{scheme}:{}", a.display())],
        )
        .unwrap();
        conn.execute("UPDATE library_root SET rel_path = ''", []).unwrap();
    }
    lib.add_root(&b).unwrap();
    run(&lib);
    CrossDrive {
        _tmp: t,
        _other: other,
        a,
        b,
        lib,
    }
}

#[test]
fn cross_drive_move_copies_verifies_sets_aside_and_undoes() {
    let CrossDrive { a, b, lib, .. } = &cross_drive(true);
    let f = file_id(lib, "trip/p.png");
    let asset = asset_of(lib, f);
    lib.tag_assets(&[asset], &["keep".into()], &[], "manual").unwrap();

    let plan = lib.plan_move(&[asset], &b.join("sorted"), None).unwrap();
    assert_eq!(plan.items.len(), 2, "{:?}", plan.problems);
    assert!(plan.items.iter().all(|i| i.action == "copy"));
    let done = lib.execute_op(plan.id).unwrap();
    assert_eq!(done.status, "done", "{:?}", done.items);
    assert!(b.join("sorted/p.png").is_file() && b.join("sorted/p.png.json").is_file());
    assert!(!a.join("trip/p.png").exists());
    let aside = a.join(format!(".alight-quarantine/{}/trip/p.png", plan.id));
    assert!(aside.is_file(), "original must be set aside, not deleted");
    let before = lib.quarantine().unwrap();
    assert_eq!(before.batches[0].stacks.len(), 1);
    assert_eq!(before.batches[0].stacks[0].files.len(), 2);
    assert!(a
        .join(format!(".alight-quarantine/{}/manifest.json", plan.id))
        .is_file());
    let c = lib.conn().unwrap();
    let (rel, asset_now): (String, i64) = c
        .query_row("SELECT rel_path, asset_id FROM file WHERE id = ?1", [f], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert!(rel.ends_with("sorted/p.png"), "{rel}");
    assert_eq!(asset_now, asset, "asset (and its tags) must survive the move");

    let undo = lib.undo_op(plan.id).unwrap();
    assert_eq!(undo.status, "done", "{:?}", undo.items);
    assert!(a.join("trip/p.png").is_file() && a.join("trip/p.png.json").is_file());
    assert!(!b.join("sorted/p.png").exists());
    assert!(b.join(format!(".alight-quarantine/{}/sorted/p.png", undo.id)).is_file());
    let after = lib.quarantine().unwrap();
    assert_eq!(after.batches[0].stacks.len(), 1);
    assert_eq!(after.batches[0].stacks[0].files.len(), 2);
    assert_ne!(after.batches[0].stacks[0].key, before.batches[0].stacks[0].key);
    let rel: String = c
        .query_row("SELECT rel_path FROM file WHERE id = ?1", [f], |r| r.get(0))
        .unwrap();
    assert!(rel.ends_with("trip/p.png"), "{rel}");
    let tags: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM asset_tag WHERE asset_id = ?1",
            [asset_of(lib, f)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tags, 1);
}

#[test]
fn eagle_import_matches_by_content() {
    let t = tempfile::tempdir().unwrap();
    let media = t.path().join("media");
    png(&media.join("x/sunset.png"), [200, 100, 0]);
    png(&media.join("x/other.png"), [0, 100, 200]);
    // Eagle keeps its own renamed copy of the file.
    let eagle = t.path().join("My.library");
    let info = eagle.join("images/KABC123.info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::copy(media.join("x/sunset.png"), info.join("夕阳.png")).unwrap();
    let size = std::fs::metadata(info.join("夕阳.png")).unwrap().len();
    std::fs::write(
        info.join("metadata.json"),
        format!(
            r#"{{"id":"KABC123","name":"夕阳","ext":"png","size":{size},"tags":["海边","日落"],
               "folders":["F1"],"annotation":"那年夏天","star":4,"isDeleted":false}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        eagle.join("metadata.json"),
        r#"{"folders":[{"id":"F0","name":"旅行","children":[{"id":"F1","name":"2019 厦门","children":[]}]}]}"#,
    )
    .unwrap();

    let lib = Library::open(&t.path().join("lib")).unwrap();
    lib.add_root(&media).unwrap();
    run(&lib);
    let dry = lib.import_eagle(t.path(), true).unwrap();
    assert_eq!((dry.items, dry.matched, dry.tags_applied), (1, 1, 2));
    assert!(lib.tags().unwrap().is_empty(), "dry run writes nothing");
    let r = lib.import_eagle(&eagle, false).unwrap();
    assert_eq!(r.matched, 1);
    let asset = asset_of(&lib, file_id(&lib, "x/sunset.png"));
    let c = lib.conn().unwrap();
    let (notes, rating): (String, i64) = c
        .query_row("SELECT notes, rating FROM asset WHERE id = ?1", [asset], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((notes.as_str(), rating), ("那年夏天", 4));
    let names: Vec<String> = lib.asset_tags(&c, asset).unwrap().into_iter().map(|t| t.name).collect();
    assert_eq!(names, vec!["日落", "海边"]);
    assert_eq!(lib.albums().unwrap()[0].name, "旅行/2019 厦门");
    // Importing again changes nothing.
    let again = lib.import_eagle(&eagle, false).unwrap();
    assert_eq!(again.notes_applied, 0);
}

use alight_core::purge::PurgeRequest;

fn purge_all(include_unverified: bool) -> PurgeRequest {
    PurgeRequest {
        all: true,
        include_unverified,
        ..Default::default()
    }
}

#[test]
fn stack_selection_only_purges_the_requested_assets_across_batches() {
    let f = setup();
    png(&f.media.join("c/dup.png"), [255, 0, 0]);
    for dir in ["a", "b"] {
        png(&f.media.join(dir).join("other.png"), [1, 2, 3]);
    }
    run(&f.lib);
    let first = [file_id(&f.lib, "b/dup.png"), file_id(&f.lib, "b/other.png")];
    let op1 = f.lib.plan_quarantine(&first, true, None).unwrap();
    f.lib.execute_op(op1.id).unwrap();
    let op2 = f
        .lib
        .plan_quarantine(&[file_id(&f.lib, "c/dup.png")], true, None)
        .unwrap();
    f.lib.execute_op(op2.id).unwrap();
    let view = f.lib.quarantine().unwrap();
    assert_eq!(view.batches.len(), 2);
    let keys: Vec<String> = view
        .batches
        .iter()
        .flat_map(|b| &b.stacks)
        .filter(|s| s.files[0].name == "dup.png")
        .map(|s| s.key.clone())
        .collect();
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
    assert!(f.lib.plan_purge_stacks(&purge_all(true), &[]).is_err());
    assert!(f
        .lib
        .plan_purge_stacks(&purge_all(true), &["unknown".into()])
        .unwrap()
        .items
        .is_empty());
    let one_batch = PurgeRequest {
        op_ids: vec![op1.id],
        ..Default::default()
    };
    assert_eq!(f.lib.plan_purge_stacks(&one_batch, &keys).unwrap().items.len(), 1);
    let across = PurgeRequest {
        op_ids: vec![op1.id, op2.id],
        ..Default::default()
    };
    let plan = f.lib.plan_purge_stacks(&across, &keys).unwrap();
    assert_eq!(plan.items.len(), 2);
    assert!(plan.items.iter().all(|i| i.src.ends_with("dup.png")));
    assert_eq!(f.lib.execute_op_confirmed(plan.id, true).unwrap().status, "done");
    let left = f.lib.quarantine().unwrap();
    assert_eq!(left.files, 1);
    assert_eq!(left.batches[0].stacks[0].files[0].name, "other.png");
    assert!(f.media.join("a/dup.png").is_file());
}

#[test]
fn unknown_files_are_separate_and_selectable_without_numeric_batch_ids() {
    let f = setup();
    let dir = f.media.join(".alight-quarantine/imported");
    png(&dir.join("a/same.png"), [1, 2, 3]);
    png(&dir.join("b/same.png"), [1, 2, 3]);
    let view = f.lib.quarantine().unwrap();
    let stacks = &view.batches[0].stacks;
    assert_eq!(stacks.len(), 2);
    assert_ne!(stacks[0].key, stacks[1].key);
    let keys = std::slice::from_ref(&stacks[0].key);
    let safe = f.lib.plan_purge_stacks(&PurgeRequest::default(), keys).unwrap();
    assert!(safe.items.is_empty());
    assert_eq!(safe.problems.len(), 1);
    let plan = f.lib.plan_purge_stacks(&purge_all(true), keys).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].src, stacks[0].files[0].path);
    assert!(plan.items[0].error.is_some());
    f.lib.execute_op_confirmed(plan.id, true).unwrap();
    assert!(Path::new(&stacks[1].files[0].path).is_file());
}

#[test]
fn purge_only_cleans_its_own_manifests_in_affected_batches() {
    let f = setup();
    let b = file_id(&f.lib, "b/dup.png");
    let op = f.lib.plan_quarantine(&[b], true, None).unwrap();
    f.lib.execute_op(op.id).unwrap();
    let root = f.media.join(".alight-quarantine");
    let replaced = root.join(op.id.to_string()).join("manifest.json");
    let foreign = root.join("imported").join("manifest.json");
    std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
    std::fs::write(&foreign, b"external data").unwrap();
    let other_op = format!(r#"{{"app":"Alight","operation":{}}}"#, op.id + 100);
    std::fs::write(&replaced, &other_op).unwrap();

    // A second, valid Alight batch with only its own manifest remaining.
    let idle = f
        .lib
        .plan_quarantine(&[file_id(&f.lib, "a/solo.png")], false, None)
        .unwrap();
    f.lib.execute_op(idle.id).unwrap();
    f.lib.undo_op(idle.id).unwrap();
    let unrelated = root.join(idle.id.to_string()).join("manifest.json");
    let before = std::fs::read(&unrelated).unwrap();

    let req = PurgeRequest {
        op_ids: vec![op.id],
        ..Default::default()
    };
    let plan = f.lib.plan_purge(&req).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(f.lib.execute_op_confirmed(plan.id, true).unwrap().status, "done");
    assert_eq!(std::fs::read_to_string(replaced).unwrap(), other_op);
    assert_eq!(std::fs::read(foreign).unwrap(), b"external data");
    assert_eq!(std::fs::read(unrelated).unwrap(), before);
}

#[test]
fn purge_needs_confirmation_and_deletes_only_quarantined_duplicates() {
    let f = setup();
    let b = file_id(&f.lib, "b/dup.png");
    let q_op = f.lib.plan_quarantine(&[b], true, None).unwrap();
    f.lib.execute_op(q_op.id).unwrap();
    let qdir = f.media.join(format!(".alight-quarantine/{}", q_op.id));
    let qfile = qdir.join("b/dup.png");
    assert!(qfile.is_file());

    let view = f.lib.quarantine().unwrap();
    assert_eq!(view.files, 1);
    assert_eq!(view.batches.len(), 1);
    assert_eq!(view.batches[0].op_id, Some(q_op.id));
    assert_eq!(view.batches[0].kind.as_deref(), Some("quarantine"));
    assert!(view.bytes > 0);

    let plan = f.lib.plan_purge(&purge_all(false)).unwrap();
    assert_eq!(plan.kind, "purge");
    assert_eq!(plan.items.len(), 1, "{:?}", plan.problems);
    assert_eq!(plan.items[0].action, "delete");
    assert!(plan.items[0].src.ends_with("dup.png"));
    assert!(!plan.undoable);
    assert!(qfile.is_file(), "planning must not touch the disk");

    // A plain execute must never delete anything.
    assert!(f.lib.execute_op(plan.id).is_err());
    assert!(qfile.is_file());

    let done = f.lib.execute_op_confirmed(plan.id, true).unwrap();
    assert_eq!(done.status, "done", "{:?}", done.items);
    assert!(!qfile.exists());
    assert!(!qdir.exists(), "empty batch folder and its manifest are removed");
    assert!(!f.media.join(".alight-quarantine").exists());
    assert!(f.media.join("a/dup.png").is_file(), "the kept copy is untouched");
    assert!(f.media.join("a/solo.png").is_file());

    let c = f.lib.conn().unwrap();
    let rows: i64 = c
        .query_row("SELECT COUNT(*) FROM file WHERE id = ?1", [b], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0, "the index forgets the deleted file");
    let status: String = c
        .query_row("SELECT status FROM operation WHERE id = ?1", [q_op.id], |r| r.get(0))
        .unwrap();
    assert_eq!(status, "purged");
    assert!(f.lib.undo_op(q_op.id).is_err(), "nothing left to restore");
    assert!(f.lib.undo_op(plan.id).is_err(), "a purge cannot be undone");
    assert!(f.lib.execute_op_confirmed(plan.id, true).is_err(), "a purge runs once");
    assert_eq!(f.lib.quarantine().unwrap().files, 0);
    let ops = f.lib.list_ops(10).unwrap();
    assert!(ops.iter().all(|o| !o.undoable), "{ops:?}");
}

#[test]
fn purge_leaves_out_what_may_be_the_last_copy() {
    let f = setup();
    let b = file_id(&f.lib, "b/dup.png");
    let q_op = f.lib.plan_quarantine(&[b], true, None).unwrap();
    f.lib.execute_op(q_op.id).unwrap();
    let qfile = f.media.join(format!(".alight-quarantine/{}/b/dup.png", q_op.id));
    // The copy that was kept disappears behind Alight's back, and a stranger shows up.
    std::fs::remove_file(f.media.join("a/dup.png")).unwrap();
    let stray = f.media.join(format!(".alight-quarantine/{}/stray.bin", q_op.id));
    std::fs::write(&stray, b"not ours").unwrap();

    let plan = f.lib.plan_purge(&purge_all(false)).unwrap();
    assert!(plan.items.is_empty(), "{:?}", plan.items);
    assert_eq!(plan.problems.len(), 2, "{:?}", plan.problems);
    let done = f.lib.execute_op_confirmed(plan.id, true).unwrap();
    assert_eq!(done.status, "done");
    assert!(qfile.is_file() && stray.is_file());
    // Still restorable.
    let undo = f.lib.undo_op(q_op.id).unwrap();
    assert_eq!(undo.status, "done", "{:?}", undo.items);
    assert!(f.media.join("b/dup.png").is_file());

    // With the override the leftover stranger goes, flagged with a warning in the plan.
    let plan = f.lib.plan_purge(&purge_all(true)).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert!(plan.items[0].error.is_some());
    let done = f.lib.execute_op_confirmed(plan.id, true).unwrap();
    assert_eq!(done.status, "done", "{:?}", done.items);
    assert!(!stray.exists());
    assert!(f.media.join("b/dup.png").is_file());
}

#[test]
fn purge_skips_files_changed_after_planning_and_only_named_batches() {
    let f = setup();
    let b = file_id(&f.lib, "b/dup.png");
    let q_op = f.lib.plan_quarantine(&[b], true, None).unwrap();
    f.lib.execute_op(q_op.id).unwrap();
    let qfile = f.media.join(format!(".alight-quarantine/{}/b/dup.png", q_op.id));

    let other = f
        .lib
        .plan_purge(&PurgeRequest {
            op_ids: vec![q_op.id + 100],
            ..Default::default()
        })
        .unwrap();
    assert!(other.items.is_empty());
    assert!(f.lib.plan_purge(&PurgeRequest::default()).is_err(), "nothing selected");

    let plan = f
        .lib
        .plan_purge(&PurgeRequest {
            op_ids: vec![q_op.id],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(plan.items.len(), 1);
    std::fs::write(&qfile, b"someone put something else here").unwrap();
    let done = f.lib.execute_op_confirmed(plan.id, true).unwrap();
    assert_eq!(done.status, "partial");
    assert_eq!(done.items[0].status, "skipped");
    assert!(qfile.is_file());
}

#[test]
fn purge_after_cross_drive_move_frees_the_original() {
    let CrossDrive { a, b, lib, .. } = &cross_drive(false);
    let asset = asset_of(lib, file_id(lib, "trip/p.png"));
    let mv = lib.plan_move(&[asset], &b.join("sorted"), None).unwrap();
    lib.execute_op(mv.id).unwrap();
    let aside = a.join(format!(".alight-quarantine/{}/trip/p.png", mv.id));
    assert!(aside.is_file());

    let plan = lib.plan_purge(&purge_all(false)).unwrap();
    assert_eq!(plan.items.len(), 1, "{:?}", plan.problems);
    let done = lib.execute_op_confirmed(plan.id, true).unwrap();
    assert_eq!(done.status, "done", "{:?}", done.items);
    assert!(!aside.exists());
    assert!(b.join("sorted/p.png").is_file(), "the moved copy stays");
    assert!(lib.undo_op(mv.id).is_err(), "the original is gone, the move is final");
    let after = lib.op_view(mv.id).unwrap();
    assert_eq!(after.status, "purged");
    assert!(!after.undoable);
}

#[test]
fn unrelated_partial_copy_survives_both_collision_and_recovery() {
    let CrossDrive { a, b, lib, .. } = &cross_drive(false);
    let tmp = b.join("sorted/p.png.alight-partial");
    std::fs::write(&tmp, b"not ours").unwrap();
    let err = alight_core::fsops::copy_verified(&a.join("trip/p.png"), &tmp).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&tmp).unwrap(), b"not ours");

    let asset = asset_of(lib, file_id(lib, "trip/p.png"));
    let mv = lib.plan_move(&[asset], &b.join("sorted"), None).unwrap();
    let c = lib.conn().unwrap();
    c.execute("UPDATE operation SET status='running' WHERE id=?1", [mv.id])
        .unwrap();
    c.execute(
        "UPDATE operation_item SET status='in_progress' WHERE operation_id=?1",
        [mv.id],
    )
    .unwrap();
    assert_eq!(lib.recover_ops().unwrap(), vec![mv.id]);
    assert_eq!(lib.op_view(mv.id).unwrap().items[0].status, "done");
    assert_eq!(std::fs::read(&tmp).unwrap(), b"not ours");
    assert!(b.join("sorted/p.png").is_file());
}

fn change_one_byte(file: &Path) {
    let mut bytes = std::fs::read(file).unwrap();
    bytes[16] ^= 1;
    std::fs::write(file, bytes).unwrap();
}

#[test]
fn cross_drive_purge_checks_both_files_against_the_journal() {
    let CrossDrive { a, b, lib, .. } = &cross_drive(false);
    let asset = asset_of(lib, file_id(lib, "trip/p.png"));
    let mv = lib.plan_move(&[asset], &b.join("sorted"), None).unwrap();
    lib.execute_op(mv.id).unwrap();
    let original = a.join(format!(".alight-quarantine/{}/trip/p.png", mv.id));
    let copy = b.join("sorted/p.png");
    let plan = lib.plan_purge(&purge_all(false)).unwrap();
    assert_eq!(plan.items.len(), 1);
    change_one_byte(&copy);
    assert!(lib.plan_purge(&purge_all(false)).unwrap().items.is_empty());
    let done = lib.execute_op_confirmed(plan.id, true).unwrap();
    assert_eq!(done.items[0].status, "skipped");
    assert!(original.is_file());

    // The two files now match each other again, but not the journal.
    change_one_byte(&original);
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&original).unwrap());
    assert!(lib.plan_purge(&purge_all(false)).unwrap().items.is_empty());
    change_one_byte(&copy);
    assert!(lib.plan_purge(&purge_all(false)).unwrap().items.is_empty());
    change_one_byte(&original);
    assert_eq!(lib.plan_purge(&purge_all(false)).unwrap().items.len(), 1);

    let c = lib.conn().unwrap();
    c.execute("UPDATE operation_item SET hash=NULL WHERE operation_id=?1", [mv.id])
        .unwrap();
    assert!(lib.plan_purge(&purge_all(false)).unwrap().items.is_empty());
    assert!(lib.plan_purge(&purge_all(true)).unwrap().items[0].error.is_some());
}

#[test]
fn cross_drive_undo_leaves_an_edited_copy_in_place_until_retry() {
    let CrossDrive { a, b, lib, .. } = &cross_drive(false);
    let asset = asset_of(lib, file_id(lib, "trip/p.png"));
    let mv = lib.plan_move(&[asset], &b.join("sorted"), None).unwrap();
    lib.execute_op(mv.id).unwrap();
    let copy = b.join("sorted/p.png");
    let original = a.join("trip/p.png");
    change_one_byte(&copy);
    let skipped = lib.undo_op(mv.id).unwrap();
    assert_eq!(skipped.status, "partial");
    assert_eq!(skipped.items[0].status, "skipped");
    assert!(lib.op_view(mv.id).unwrap().undoable);
    assert!(copy.is_file());
    assert!(!original.exists());
    change_one_byte(&copy);
    assert_eq!(lib.undo_op(mv.id).unwrap().status, "done");
    assert!(original.is_file());
    assert!(!copy.exists());
}

#[test]
fn purge_after_cross_drive_undo_can_use_a_legacy_copy_hash() {
    let CrossDrive { a, b, lib, .. } = &cross_drive(false);
    let asset = asset_of(lib, file_id(lib, "trip/p.png"));
    let mv = lib.plan_move(&[asset], &b.join("sorted"), None).unwrap();
    lib.execute_op(mv.id).unwrap();
    let undo = lib.undo_op(mv.id).unwrap();
    let original = a.join("trip/p.png");
    let leftover = b.join(format!(".alight-quarantine/{}/sorted/p.png", undo.id));
    assert!(leftover.is_file());
    let c = lib.conn().unwrap();
    c.execute("UPDATE operation_item SET hash=NULL WHERE operation_id=?1", [undo.id])
        .unwrap();
    let plan = lib.plan_purge(&purge_all(false)).unwrap();
    assert_eq!(plan.items.len(), 1);
    change_one_byte(&original);
    assert_eq!(
        lib.execute_op_confirmed(plan.id, true).unwrap().items[0].status,
        "skipped"
    );
    assert!(leftover.is_file());
    change_one_byte(&original);
    let fresh = lib.plan_purge(&purge_all(false)).unwrap();
    assert_eq!(lib.execute_op_confirmed(fresh.id, true).unwrap().status, "done");
    assert!(original.is_file());
    assert!(!leftover.exists());
}

#[test]
fn purge_checks_the_other_copy_again_when_it_runs() {
    let f = setup();
    let b = file_id(&f.lib, "b/dup.png");
    let q_op = f.lib.plan_quarantine(&[b], true, None).unwrap();
    f.lib.execute_op(q_op.id).unwrap();
    let qfile = f.media.join(format!(".alight-quarantine/{}/b/dup.png", q_op.id));

    let plan = f.lib.plan_purge(&purge_all(false)).unwrap();
    assert_eq!(plan.items.len(), 1, "{:?}", plan.problems);
    assert!(plan.items[0].error.is_none());
    // The plan sits there, and meanwhile the copy that was kept disappears.
    std::fs::remove_file(f.media.join("a/dup.png")).unwrap();

    let done = f.lib.execute_op_confirmed(plan.id, true).unwrap();
    assert_eq!(done.status, "partial", "{:?}", done.items);
    assert_eq!(done.items[0].status, "skipped");
    assert!(done.items[0].error.as_deref().unwrap().contains("建立计划之后"));
    assert!(qfile.is_file(), "what is now the last copy stays");
    let p = f.lib.op_progress(plan.id).unwrap();
    assert_eq!((p.files, p.done, p.skipped, p.bytes_done), (1, 0, 1, 0));
    assert_eq!(p.status, "partial");

    // Still restorable.
    let undo = f.lib.undo_op(q_op.id).unwrap();
    assert_eq!(undo.status, "done", "{:?}", undo.items);
    assert!(f.media.join("b/dup.png").is_file());
    // The batch folder that only holds its manifest now is not listed.
    assert!(f.media.join(format!(".alight-quarantine/{}", q_op.id)).is_dir());
    let view = f.lib.quarantine().unwrap();
    assert!(view.batches.is_empty(), "{:?}", view.batches);
    assert!(view.volumes.is_empty(), "{:?}", view.volumes);
}

#[test]
fn purge_does_not_trust_a_quarantined_file_that_was_replaced() {
    let f = setup();
    let b = file_id(&f.lib, "b/dup.png");
    let q_op = f.lib.plan_quarantine(&[b], true, None).unwrap();
    f.lib.execute_op(q_op.id).unwrap();
    let qfile = f.media.join(format!(".alight-quarantine/{}/b/dup.png", q_op.id));
    // Something else now sits under the quarantined name; the kept copy says nothing about it.
    std::fs::write(&qfile, b"someone put something else here").unwrap();

    let plan = f.lib.plan_purge(&purge_all(false)).unwrap();
    assert!(plan.items.is_empty(), "{:?}", plan.items);
    assert_eq!(plan.problems.len(), 1, "{:?}", plan.problems);
    f.lib.execute_op_confirmed(plan.id, true).unwrap();
    assert!(qfile.is_file());
}

#[test]
fn purge_that_hits_an_error_is_closed_and_can_be_planned_again() {
    let f = setup();
    png(&f.media.join("c/dup.png"), [255, 0, 0]);
    run(&f.lib);
    let ids = [file_id(&f.lib, "b/dup.png"), file_id(&f.lib, "c/dup.png")];
    let q_op = f.lib.plan_quarantine(&ids, true, None).unwrap();
    assert_eq!(f.lib.execute_op(q_op.id).unwrap().status, "done");
    let qb = f.media.join(format!(".alight-quarantine/{}/b/dup.png", q_op.id));
    let qc = f.media.join(format!(".alight-quarantine/{}/c/dup.png", q_op.id));

    let plan = f.lib.plan_purge(&purge_all(false)).unwrap();
    assert_eq!(plan.items.len(), 2, "{:?}", plan.problems);
    // The second file changes after planning, and writing down "skipped" for it fails
    // (stands in for a full disk or a locked database in the middle of a purge).
    std::fs::write(&qc, b"changed").unwrap();
    let c = f.lib.conn().unwrap();
    c.execute_batch(
        "CREATE TRIGGER boom BEFORE UPDATE ON operation_item
         WHEN NEW.status = 'skipped' AND NEW.error NOT LIKE '清理中途出错%'
         BEGIN SELECT RAISE(FAIL, 'boom'); END;",
    )
    .unwrap();
    let err = f.lib.execute_op_confirmed(plan.id, true).unwrap_err();
    assert!(format!("{err:#}").contains("boom"), "{err:#}");
    c.execute_batch("DROP TRIGGER boom").unwrap();

    // Not stuck in "running": the deleted file is recorded, the other one is left alone.
    let view = f.lib.op_view(plan.id).unwrap();
    assert_eq!(view.status, "partial");
    let states: Vec<&str> = view.items.iter().map(|i| i.status.as_str()).collect();
    assert_eq!(states, ["done", "skipped"], "{:?}", view.items);
    assert!(!qb.exists() && qc.is_file());
    assert!(f.lib.execute_op_confirmed(plan.id, true).is_err(), "a purge runs once");
    assert!(f.lib.recover_ops().unwrap().is_empty(), "nothing left to recover");
    let left: i64 = c
        .query_row("SELECT COUNT(*) FROM file WHERE state = 'quarantined'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(left, 1);

    // A fresh plan works; the changed file is reported, not deleted.
    let again = f.lib.plan_purge(&purge_all(false)).unwrap();
    assert!(again.items.is_empty(), "{:?}", again.items);
    assert_eq!(again.problems.len(), 1, "{:?}", again.problems);
    assert_eq!(f.lib.execute_op_confirmed(again.id, true).unwrap().status, "done");
    assert!(qc.is_file());
    assert!(f.media.join("a/dup.png").is_file());
}

#[test]
fn operations_run_while_indexing_and_the_scan_keeps_moved_files() {
    let f = setup();
    // Many new files, so the next indexing run takes a while.
    for d in 0..20 {
        for n in 0..60 {
            png(&f.media.join(format!("bulk{d:02}/{n:03}.png")), [d as u8, n as u8, 7]);
        }
    }
    let solo = file_id(&f.lib, "a/solo.png");
    let asset = asset_of(&f.lib, solo);
    let plan = f.lib.plan_move(&[asset], &f.media.join("bulk19"), None).unwrap();

    std::thread::scope(|s| {
        assert!(f.lib.progress.try_start());
        let scan = s.spawn(|| {
            f.lib.run_pipeline().unwrap();
            f.lib.progress.finish();
        });
        // A background task no longer turns the operation away.
        let done = f.lib.execute_op(plan.id).unwrap();
        assert_eq!(done.status, "done", "{:?}", done.items);
        scan.join().unwrap();
    });
    assert!(f.media.join("bulk19/solo.png").exists());
    run(&f.lib);
    let c = f.lib.conn().unwrap();
    let (state, rel, asset_now): (String, String, i64) = c
        .query_row("SELECT state, rel_path, asset_id FROM file WHERE id = ?1", [solo], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!((state.as_str(), rel.ends_with("bulk19/solo.png")), ("present", true));
    assert_eq!(asset_now, asset, "the moved file keeps its asset");
    let rows: i64 = c
        .query_row("SELECT COUNT(*) FROM file WHERE rel_path LIKE '%solo.png' AND state = 'present'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 2, "bulk19/solo.png and sorted/solo.png, no duplicate row");
}

#[test]
fn moved_files_count_as_seen_by_a_scan_in_progress() {
    let f = setup();
    let solo = file_id(&f.lib, "a/solo.png");
    let plan = f.lib.plan_move(&[asset_of(&f.lib, solo)], &f.media.join("b"), None).unwrap();
    // What a scan does when it starts.
    f.lib.conn().unwrap().execute("UPDATE file SET seen_scan = 0", []).unwrap();
    f.lib.execute_op(plan.id).unwrap();
    let seen: i64 = f
        .lib
        .conn()
        .unwrap()
        .query_row("SELECT seen_scan FROM file WHERE id = ?1", [solo], |r| r.get(0))
        .unwrap();
    assert_eq!(seen, 1);
}

#[test]
fn an_interrupted_cross_drive_copy_removes_only_its_own_temporary_file() {
    let CrossDrive { b, lib, .. } = &cross_drive(true);
    let asset = asset_of(lib, file_id(lib, "trip/p.png"));
    let plan = lib.plan_move(&[asset], &b.join("sorted"), None).unwrap();
    assert_eq!(plan.items.len(), 2);
    let c = lib.conn().unwrap();
    let items: Vec<(i64, String)> = {
        let mut st = c
            .prepare("SELECT id, dst_rel FROM operation_item WHERE operation_id = ?1 ORDER BY seq")
            .unwrap();
        st.query_map([plan.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    // What a crash in the middle of copying leaves: a half-written temporary file whose name
    // was journaled. For the first item the crash came before its disk ID was journaled; the
    // second item's journaled ID does not match the file found there, so it is not ours.
    let mut leftovers = Vec::new();
    for (n, (id, dst_rel)) in items.iter().enumerate() {
        let dir = dst_rel.rsplit_once('/').map_or("", |(d, _)| d);
        let rel = format!("{dir}/.{id}-1.alight-partial");
        leftovers.push((*id, rel, n == 1));
    }
    // dst_rel is relative to the drive, and every target is in b/sorted.
    let mount = |rel: &str| -> PathBuf { b.join("sorted").join(rel.rsplit('/').next().unwrap()) };
    for (id, rel, foreign) in &leftovers {
        std::fs::write(mount(rel), b"half").unwrap();
        c.execute(
            "UPDATE operation_item SET status = 'in_progress', partial_rel = ?2, partial_id = ?3 WHERE id = ?1",
            rusqlite::params![id, rel, foreign.then_some("not-this-file")],
        )
        .unwrap();
    }
    c.execute("UPDATE operation SET status = 'running' WHERE id = ?1", [plan.id]).unwrap();
    assert_eq!(lib.recover_ops().unwrap(), vec![plan.id]);
    let view = lib.op_view(plan.id).unwrap();
    assert_eq!(view.status, "done", "{:?}", view.items);
    assert!(b.join("sorted/p.png").is_file() && b.join("sorted/p.png.json").is_file());
    assert!(!mount(&leftovers[0].1).exists(), "our own leftover is removed");
    assert!(mount(&leftovers[1].1).exists(), "a file that is not ours stays");
}

#[test]
fn deleting_an_asset_sets_all_its_files_aside_and_keeps_its_tags() {
    let f = setup();
    let asset = asset_of(&f.lib, file_id(&f.lib, "a/solo.png"));
    f.lib.tag_assets(&[asset], &["家人".into()], &[], "manual").unwrap();

    let plan = f.lib.plan_delete(&[asset], Some("删除")).unwrap();
    assert_eq!(plan.items.len(), 2, "the photo and its sidecar");
    assert!(f.media.join("a/solo.png").exists(), "planning must not touch the disk");
    assert_eq!(f.lib.execute_op(plan.id).unwrap().status, "done");
    assert!(!f.media.join("a/solo.png").exists() && !f.media.join("a/solo.png.json").exists());
    assert!(f.lib.plan_delete(&[asset], None).is_err(), "nothing left to delete");

    // Emptying the quarantine does not take the only copy by default.
    let purge = f.lib.plan_purge(&alight_core::purge::PurgeRequest { op_ids: vec![plan.id], ..Default::default() });
    assert!(purge.map(|p| p.items.iter().all(|i| !i.src.ends_with("solo.png"))).unwrap_or(true));

    assert_eq!(f.lib.undo_op(plan.id).unwrap().status, "done");
    assert!(f.media.join("a/solo.png").exists() && f.media.join("a/solo.png.json").exists());
    let c = f.lib.conn().unwrap();
    let back = asset_of(&f.lib, file_id(&f.lib, "a/solo.png"));
    assert_eq!(f.lib.asset_tags(&c, back).unwrap().len(), 1);
}
