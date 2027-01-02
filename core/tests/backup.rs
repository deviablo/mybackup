mod common;
use backup_core::models::*;
use backup_core::restore::ConflictMode;
use backup_core::service::{FolderBlock, Notice};
use backup_core::set::is_valid_alias;
use backup_core::*;
use chrono::Duration;
use common::*;
use futures_lite::future::block_on;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;

#[test]
fn first_run_copies_everything_and_second_run_nothing() {
    let w = World::new();
    let src = w.write(w.doc("sub/a.txt"), "one");
    w.setup();
    assert_eq!(w.stored("sub/a.txt").as_deref(), Some("one"));
    assert_eq!(fs::metadata(src).unwrap().modified().unwrap(), fs::metadata(w.set().file_path("Documents", "sub/a.txt")).unwrap().modified().unwrap());
    assert_eq!(w.count(Notice::FirstDone), 1);
    let log = w.run();
    assert_eq!((log.outcome, log.unchanged), (Outcome::NoChanges, 1));
}

#[test]
fn only_differences_are_transferred() {
    let w = World::new();
    w.write(w.doc("same.txt"), "same");
    w.write(w.doc("chg.txt"), "old");
    w.write(w.doc("del.txt"), "gone");
    w.setup();
    w.pass(Duration::hours(1));
    w.write(w.doc("chg.txt"), "new content");
    w.write(w.doc("new.txt"), "new");
    fs::remove_file(w.doc("del.txt")).unwrap();
    let log = w.run();
    assert_eq!((log.new, log.changed, log.deleted, log.unchanged), (1, 1, 1, 1));
    assert_eq!(w.stored("chg.txt").as_deref(), Some("new content"));
    let gone = w.deleted();
    let text = |old| fs::read_to_string(&gone.iter().find(|d| d.old_version == old).unwrap().full_path).unwrap();
    assert_eq!((gone.len(), text(false), text(true)), (2, "gone".into(), "old".into()));
}

#[test]
fn same_size_but_newer_date_counts_as_changed() {
    let w = World::new();
    w.write(w.doc("a.txt"), "AAAA");
    w.setup();
    w.pass(Duration::hours(1));
    w.write(w.doc("a.txt"), "BBBB");
    w.run();
    assert_eq!(w.stored("a.txt").as_deref(), Some("BBBB"));
}

#[test]
fn deleted_files_stay_30_days() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    fs::remove_file(w.doc("a.txt")).unwrap();
    w.run();
    w.pass(Duration::hours(24 * 30 - 2));
    w.run();
    assert_eq!(w.deleted().len(), 1);
    w.pass(Duration::hours(4));
    assert_eq!(w.run().purged, 1);
    assert!(w.deleted().is_empty());
}

#[test]
fn missing_folder_is_not_treated_as_deleted() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    fs::rename(w.doc(""), w.root.join("gone")).unwrap();
    let log = w.run();
    assert_eq!((log.outcome, log.missing_folders), (Outcome::Hint, vec!["Documents".to_string()]));
    assert_eq!(w.stored("a.txt").as_deref(), Some("x"));
}

#[test]
fn unreadable_places_are_reported_and_not_treated_as_deleted() {
    let w = World::new();
    w.write(w.doc("secret/a.txt"), "x");
    w.write(w.doc("b.txt"), "old");
    w.setup();
    w.pass(Duration::hours(1));
    w.write(w.doc("b.txt"), "new!");
    let mode = |p: &Path, m| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    mode(&w.doc("secret"), 0o000);
    mode(&w.doc("b.txt"), 0o000);
    let log = w.run();
    mode(&w.doc("secret"), 0o755);
    mode(&w.doc("b.txt"), 0o644);
    assert_eq!((log.deleted, log.outcome, log.skipped), (0, Outcome::Hint, 2), "do not run the tests as root");
    assert!(log.items.iter().all(|i| i.reason == SkipReason::Denied));
    assert_eq!((w.stored("secret/a.txt").as_deref(), w.stored("b.txt").as_deref()), (Some("x"), Some("old")));
    assert_eq!(w.run().outcome, Outcome::Ok);
    assert_eq!(w.stored("b.txt").as_deref(), Some("new!"));
}

#[test]
fn too_little_space_changes_nothing() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.pc.now.lock().unwrap().free = 1000;
    w.write(w.doc("b.txt"), "y");
    fs::remove_file(w.doc("a.txt")).unwrap();
    assert_eq!(w.run().outcome, Outcome::Full);
    assert_eq!((w.stored("a.txt").as_deref(), w.stored("b.txt")), (Some("x"), None));
    w.pc.now.lock().unwrap().free = 1 << 40;
    assert_eq!(w.run().outcome, Outcome::Ok);
}

/// Stops the run while the given file is being checked.
fn stop_at(w: &World, n: usize) {
    let (count, stopped) = (AtomicUsize::new(0), Arc::new(AtomicUsize::new(0)));
    let (s, weak) = (stopped.clone(), std::rc::Rc::downgrade(&w.service));
    w.service.on_progress(move || {
        if let Some(x) = weak.upgrade().filter(|x| x.progress().is_some_and(|p| p.done >= n)) {
            x.cancel();
            s.store(1, SeqCst);
        }
    });
    // The work waits until the window has heard about it.
    w.before_check(move |_| {
        while count.load(SeqCst) + 1 >= n && stopped.load(SeqCst) == 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        count.fetch_add(1, SeqCst);
    });
}

#[test]
fn cancelled_run_continues_where_it_stopped() {
    let mut w = World::new();
    w.setup();
    for i in 0..100 {
        w.write(w.doc(&format!("f{i:03}.txt")), &format!("content {i}"));
    }
    stop_at(&w, 40);
    let first = w.run();
    assert_eq!(first.outcome, Outcome::Cancelled);
    assert!((1..100).contains(&first.new), "{}", first.new);
    w.start();
    w.before_check(|_| {});
    block_on(w.service.refresh());
    let second = w.run();
    assert_eq!((second.outcome, first.new + second.new, second.unchanged), (Outcome::Ok, 100, first.new));
    assert!(!w.set().temp_dir().exists());
}

#[test]
fn pulled_drive_interrupts_and_plugging_in_resumes() {
    let w = World::new();
    w.setup();
    for i in 0..60 {
        w.write(w.doc(&format!("f{i:03}.txt")), &format!("content {i}"));
    }
    let (drive, away) = (w.pc.drive_path("E"), w.pc.drives.join("unplugged"));
    let (pc, d, a, n) = (w.pc.clone(), drive.clone(), away.clone(), AtomicUsize::new(0));
    w.before_check(move |_| {
        if n.fetch_add(1, SeqCst) == 20 {
            fs::rename(&d, &a).unwrap();
            pc.now.lock().unwrap().plugged.clear();
        }
    });
    assert_eq!(w.run().outcome, Outcome::Interrupted);
    assert!(w.service.config().pending);
    assert!(!drive.exists(), "nothing may be written to the empty mount point");
    w.tick(false);
    assert_eq!(w.last().outcome, Outcome::Interrupted);
    fs::rename(&away, &drive).unwrap();
    w.plug(&["E"]);
    w.tick(true);
    let l = w.last();
    assert_eq!((l.outcome, l.trigger, l.new + l.unchanged), (Outcome::Ok, Trigger::Resumed, 60));
}

#[test]
fn missed_run_is_caught_up_when_the_drive_returns() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.plug(&[]);
    w.write(w.doc("b.txt"), "y");
    w.pass(Duration::hours(9));
    w.tick(false);
    w.tick(false);
    assert_eq!((w.last().outcome, w.last().runs), (Outcome::Missing, 1));
    w.plug(&["E"]);
    w.tick(true);
    assert_eq!((w.last().outcome, w.last().trigger), (Outcome::Ok, Trigger::CaughtUp));
    assert_eq!(w.count(Notice::DriveMissing), 1);
}

#[test]
fn deleted_backup_is_not_mistaken_for_a_missing_drive() {
    let w = World::new();
    w.write(w.doc("a.txt"), "a");
    w.setup();
    assert!(w.service.empty_drive().is_none());
    let (dir, bin) = (w.pc.drive_path("E").join("Backup"), w.pc.drives.join("bin"));
    fs::rename(&dir, &bin).unwrap();
    assert_eq!(w.run().outcome, Outcome::Gone);
    assert!(w.service.empty_drive().is_some() && !dir.exists());
    // Back from the trash: found and continued without any help.
    w.write(w.doc("b.txt"), "b");
    fs::rename(&bin, &dir).unwrap();
    w.tick(false);
    assert!(w.service.empty_drive().is_none());
    assert_eq!(w.stored("b.txt").as_deref(), Some("b"));
    // Gone for good: a new backup on the same drive.
    fs::remove_dir_all(&dir).unwrap();
    w.run();
    block_on(w.service.switch_drive("uuid:E")).unwrap();
    assert_eq!(w.stored("a.txt").as_deref(), Some("a"));
    w.plug(&[]);
    assert_eq!(w.run().outcome, Outcome::Missing);
    assert!(w.service.empty_drive().is_none());
}

#[test]
fn pc_was_off_at_the_planned_time() {
    let mut w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.pass(Duration::days(3));
    w.write(w.doc("b.txt"), "y");
    w.start();
    w.tick(false);
    assert_eq!((w.last().outcome, w.last().trigger), (Outcome::Ok, Trigger::CaughtUp));
    assert!(w.service.config().next_due.unwrap() > w.now());
}

#[test]
fn wrong_clock_does_not_stop_the_daily_backup() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    let far = w.now() + Duration::days(2000);
    w.service.edit(|c| c.next_due = Some(far));
    w.tick(false);
    assert!(w.service.config().next_due.unwrap() - w.now() <= Duration::hours(25));
}

#[test]
fn crash_during_a_run_is_continued_at_start() {
    let mut w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.service.edit(|c| c.run_active = true);
    w.service.save();
    w.write(w.doc("b.txt"), "y");
    w.start();
    assert_eq!(w.service.config().last_state, RunState::Interrupted);
    w.tick(false);
    assert_eq!((w.last().outcome, w.last().trigger), (Outcome::Ok, Trigger::Resumed));
}

#[test]
fn settings_that_cannot_be_written_do_not_stop_a_run() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.write(w.doc("b.txt"), "y");
    let data = w.root.join("data0");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o500)).unwrap();
    let log = w.run();
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(log.outcome, Outcome::Ok);
}

#[test]
fn another_mount_point_does_not_matter() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    fs::remove_dir(w.pc.drive_path("F")).unwrap();
    fs::rename(w.pc.drive_path("E"), w.pc.drive_path("F")).unwrap();
    w.plug(&["F"]);
    assert_eq!(w.run().outcome, Outcome::NoChanges);
}

#[test]
fn links_and_pipes_are_left_alone() {
    let w = World::new();
    w.write(w.root.join("foreign/x.txt"), "x");
    w.write(w.doc("a.txt"), "a");
    std::os::unix::fs::symlink(w.root.join("foreign"), w.doc("link")).unwrap();
    std::os::unix::fs::symlink(w.root.join("foreign/x.txt"), w.doc("link.txt")).unwrap();
    std::os::unix::fs::symlink(w.doc(""), w.doc("circle")).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(w.doc("pipe")).status().unwrap().success());
    w.setup();
    assert_eq!((w.last().new, w.last().outcome), (1, Outcome::Ok));
}

#[test]
fn file_and_folder_may_swap_names() {
    let w = World::new();
    w.write(w.doc("x"), "file");
    w.write(w.doc("y/a.txt"), "folder");
    w.setup();
    fs::remove_file(w.doc("x")).unwrap();
    fs::remove_dir_all(w.doc("y")).unwrap();
    w.write(w.doc("x/a.txt"), "1");
    w.write(w.doc("y"), "2");
    assert_eq!(w.run().outcome, Outcome::Ok);
    assert_eq!((w.stored("x/a.txt").as_deref(), w.stored("y").as_deref()), (Some("1"), Some("2")));
}

#[test]
fn removed_folder_is_kept_30_days_and_can_be_restored() {
    let w = World::new();
    let p = w.pc.known_path(known::PICTURES).join("p.jpg");
    w.write(&p, "picture");
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.service.edit_folders(|all| w.service.deactivate(all, "Pictures"));
    assert_eq!(w.run().deleted, 1);
    fs::remove_file(&p).unwrap();
    let item = w.service.item_of(&w.deleted()[0]).unwrap();
    assert_eq!(block_on(w.service.restore(vec![item], ConflictMode::KeepBoth)).restored, 1);
    assert_eq!(fs::read_to_string(&p).unwrap(), "picture");
    assert!(w.deleted().is_empty());
}

#[test]
fn restore_respects_existing_files() {
    for (mode, expected, copy) in [(ConflictMode::KeepBoth, "current", true), (ConflictMode::Replace, "old", false), (ConflictMode::KeepExisting, "current", false)] {
        let w = World::new();
        w.write(w.doc("a.txt"), "old");
        w.setup();
        w.pass(Duration::hours(1));
        w.write(w.doc("a.txt"), "current");
        let items = w.service.files_of(&w.set(), Some("Documents")).unwrap();
        block_on(w.service.restore(items, mode));
        assert_eq!((w.read("a.txt").as_str(), w.doc("a (restored).txt").exists()), (expected, copy));
        assert_eq!(w.stored("a.txt").as_deref(), Some("old"));
    }
}

#[test]
fn new_pc_finds_the_backup_and_gets_everything_back() {
    let mut w = World::new();
    let mut folders = vec![];
    w.service.add_folder(&mut folders, Some(known::DOCUMENTS), None);
    let own = w.pc.home().join("Projects");
    w.write(own.join("p.txt"), "project");
    w.write(w.doc("sub/a.txt"), "one");
    w.service.add_folder(&mut folders, None, Some(&own));
    w.setup_folders(folders, 7);

    w.new_pc("new-name");
    w.pass(Duration::days(1));
    w.write(w.doc("already-here.txt"), "new here");
    let found = block_on(w.service.find_foreign());
    assert_eq!(found.len(), 1);
    let map = w.service.map_folders(&found[0].info);
    assert!(!map.iter().any(|f| w.service.needs_place(f)));
    block_on(w.service.adopt(&found[0], map));
    w.tick(false);
    assert!(w.service.log().is_empty()); // no backup before the files are back

    let r = block_on(w.service.recover());
    assert!(r.complete() && r.restored == 2);
    assert_eq!(w.read("sub/a.txt"), "one");
    assert_eq!(fs::read_to_string(w.pc.home().join("Projects/p.txt")).unwrap(), "project");
    assert_eq!((w.service.config().setup_done, w.service.config().hour), (true, 7));
    let log = w.run();
    assert_eq!((log.new, log.changed, log.deleted), (1, 0, 0));
}

#[test]
fn interrupted_recovery_continues_after_restart() {
    let mut w = World::new();
    for i in 0..80 {
        w.write(w.doc(&format!("f{i}.txt")), &format!("x{i}"));
    }
    w.setup();
    w.new_pc("n");
    let set = block_on(w.service.find_foreign()).remove(0);
    block_on(w.service.adopt(&set, w.service.map_folders(&set.info)));
    stop_at(&w, 30);
    assert!(block_on(w.service.recover()).cancelled);
    w.start();
    w.before_check(|_| {});
    assert!(w.service.config().recovering);
    block_on(w.service.refresh());
    w.tick(false);
    assert!(w.service.log().is_empty());
    assert!(block_on(w.service.recover()).complete());
    assert_eq!(fs::read_dir(w.doc("")).unwrap().count(), 80);
    assert_eq!(w.run().outcome, Outcome::NoChanges);
}

#[test]
fn fresh_setup_leaves_the_old_backup_alone() {
    let mut w = World::new();
    w.write(w.doc("a.txt"), "old");
    w.setup();
    let old = w.set().root;
    w.new_pc("n");
    w.write(w.doc("b.txt"), "new");
    w.setup();
    assert_ne!(old, w.set().root);
    assert_eq!(fs::read_to_string(old.join("Files/Documents/a.txt")).unwrap(), "old");
    let foreign = block_on(w.service.find_foreign()).remove(0);
    block_on(w.service.fetch_foreign(&foreign));
    assert_eq!(w.read("a.txt"), "old");
    assert!(old.join("Files/Documents/a.txt").exists());
}

#[test]
fn switching_drives_and_back_reuses_each_backup() {
    let w = World::new();
    w.plug(&["E", "F"]);
    w.write(w.doc("a.txt"), "x");
    w.setup();
    block_on(w.service.switch_drive("uuid:F")).unwrap();
    assert_eq!(w.last().new, 1);
    block_on(w.service.switch_drive("uuid:E")).unwrap();
    assert_eq!(w.last().outcome, Outcome::NoChanges);
}

#[test]
fn damaged_description_falls_back_to_the_copy() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.run();
    fs::write(w.set().root.join("backup.json"), "{ broken").unwrap();
    assert_eq!(w.run().outcome, Outcome::NoChanges);
}

#[test]
fn names_cannot_lead_out_of_the_backup() {
    for (a, ok) in [("..", false), ("../x", false), ("..\\x", false), ("a/b", false), ("", false), ("C:", false), ("Pictures", true)] {
        assert_eq!(is_valid_alias(a), ok, "{a}");
    }
}

#[test]
fn folder_rules() {
    let w = World::new();
    block_on(w.service.refresh());
    let mut all = vec![];
    w.service.add_folder(&mut all, Some(known::DOCUMENTS), None);
    let e = w.pc.drive_path("E");
    let b = |p: &Path| w.service.check_folder(p, &all, Some(&e));
    assert_eq!(b(&w.doc("sub")), Some(FolderBlock::AlreadyIncluded("Documents".into())));
    assert_eq!(b(&e.join("x")), Some(FolderBlock::OnBackupDrive));
    assert_eq!(b(&e), Some(FolderBlock::WholeDrive));
    assert_eq!(b(Path::new("/")), Some(FolderBlock::WholeDrive));
    assert_eq!(b(Path::new("/etc/ssh")), Some(FolderBlock::System));
    assert_eq!(b(&w.pc.home().join("Documents2")), None);
    // On Linux this is another folder.
    assert_eq!(b(&w.pc.home().join("documents")), None);
    w.service.add_folder(&mut all, None, Some(&w.root.join("a/Photos")));
    assert_eq!(w.service.add_folder(&mut all, None, Some(&w.root.join("b/Photos"))).alias, "Photos (2)");
    w.service.add_folder(&mut all, None, Some(&w.root.join("a")));
    assert_eq!(w.service.add_folder(&mut all, None, Some(&w.root.join("x: y"))).alias, "x_ y");
    assert_eq!(all.iter().filter(|f| f.active).map(|f| f.alias.as_str()).collect::<Vec<_>>(), ["Documents", "Photos (2)", "a", "x_ y"]);
}

#[test]
fn everything_else_leaves_out_program_data_and_other_folders() {
    let w = World::new();
    for f in ["Downloads/a.pdf", ".ssh/id", ".bashrc", ".cache/x", ".config/app/x", ".local/share/Trash/x", ".var/app/x", "Projects/p", "Music/song"] {
        w.write(w.pc.home().join(f), "x");
    }
    let mut folders = vec![];
    w.service.add_folder(&mut folders, Some(known::REST), None);
    w.service.add_folder(&mut folders, None, Some(&w.pc.home().join("Projects")));
    w.setup_folders(folders, 20);
    let mut files: Vec<_> = w.set().stored("Everything else", &no_cancel()).unwrap().into_keys().collect();
    files.sort();
    assert_eq!(files, [".bashrc", ".ssh/id", "Downloads/a.pdf"]);
    // What is left out there may still be picked by hand.
    let c = w.service.active_folders();
    assert_eq!(w.service.check_folder(&w.pc.home().join(".config"), &c, None), None);
}

#[test]
fn restoring_into_a_vanished_folder_restores_all_of_it() {
    let w = World::new();
    w.write(w.doc("a.txt"), "a");
    w.write(w.doc("b.txt"), "b");
    w.setup();
    fs::remove_dir_all(w.doc("")).unwrap();
    let one = w.service.files_of(&w.set(), Some("Documents")).unwrap().into_iter().take(1).collect();
    let (items, whole, conflicts) = block_on(w.service.complete(&w.set(), one)).unwrap();
    assert_eq!((whole, items.len(), conflicts), (vec!["Documents".to_string()], 2, 0));
    block_on(w.service.restore(items, ConflictMode::KeepBoth));
    assert_eq!(w.run().outcome, Outcome::NoChanges);
}
