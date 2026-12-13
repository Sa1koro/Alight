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

#[test]
fn cross_drive_move_copies_verifies_sets_aside_and_undoes() {
    use std::os::unix::fs::MetadataExt;
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    let t = tempfile::tempdir().unwrap();
    if std::fs::metadata(other.path()).unwrap().dev() == std::fs::metadata(t.path()).unwrap().dev() {
        return; // no second filesystem available
    }
    let a = t.path().join("a");
    let b = other.path().join("b");
    png(&a.join("trip/p.png"), [1, 2, 3]);
    std::fs::write(a.join("trip/p.png.json"), br#"{"title":"p"}"#).unwrap();
    std::fs::create_dir_all(b.join("sorted")).unwrap();
    let lib = Library::open(&t.path().join("lib")).unwrap();
    lib.add_root(&a).unwrap();
    lib.add_root(&b).unwrap();
    run(&lib);
    let f = file_id(&lib, "trip/p.png");
    let asset = asset_of(&lib, f);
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
    let rel: String = c
        .query_row("SELECT rel_path FROM file WHERE id = ?1", [f], |r| r.get(0))
        .unwrap();
    assert!(rel.ends_with("trip/p.png"), "{rel}");
    let tags: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM asset_tag WHERE asset_id = ?1",
            [asset_of(&lib, f)],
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
    use std::os::unix::fs::MetadataExt;
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    let t = tempfile::tempdir().unwrap();
    if std::fs::metadata(other.path()).unwrap().dev() == std::fs::metadata(t.path()).unwrap().dev() {
        return; // no second filesystem available
    }
    let a = t.path().join("a");
    let b = other.path().join("b");
    png(&a.join("trip/p.png"), [1, 2, 3]);
    std::fs::create_dir_all(b.join("sorted")).unwrap();
    let lib = Library::open(&t.path().join("lib")).unwrap();
    lib.add_root(&a).unwrap();
    lib.add_root(&b).unwrap();
    run(&lib);
    let asset = asset_of(&lib, file_id(&lib, "trip/p.png"));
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
