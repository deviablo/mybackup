//! What happens when drives, connections, clocks or other PCs do not behave.
mod common;
use backup_core::engine::Engine;
use backup_core::models::*;
use backup_core::restore::ConflictMode;
use backup_core::service::Notice;
use backup_core::*;
use chrono::Duration;
use common::*;
use futures_lite::future::block_on;
use std::cell::Cell;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use uuid::Uuid;

/// False if the backups of the tests are on a file system that knows no permissions.
fn keeps_permissions() -> bool {
    std::env::var("BACKUP_TEST_FORMAT").map_or(true, |f| f == "ext4" || f == "btrfs")
}
fn mode_of(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}
fn chmod(p: &Path, m: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
}

#[test]
fn wrongly_written_copy_is_noticed_and_written_again() {
    let w = World::new();
    w.setup();
    w.write(w.doc("a.txt"), "important");
    let times = Arc::new(AtomicUsize::new(0));
    let t = times.clone();
    w.damage(move || t.fetch_add(1, SeqCst) < 2);
    assert_eq!(w.run().outcome, Outcome::Ok);
    assert_eq!((times.load(SeqCst), w.stored("a.txt").as_deref()), (3, Some("important")));
}

#[test]
fn drive_that_always_writes_wrong_data_is_reported_and_the_old_copy_stays() {
    let w = World::new();
    w.write(w.doc("a.txt"), "old");
    w.setup();
    w.pass(Duration::hours(1));
    w.write(w.doc("a.txt"), "newer");
    w.damage(|| true);
    let log = w.run();
    assert_eq!((log.outcome, log.items[0].reason), (Outcome::Hint, SkipReason::Damaged));
    assert_eq!(w.stored("a.txt").as_deref(), Some("old"));
}

#[test]
fn copy_that_went_bad_later_is_replaced_and_kept_aside() {
    let w = World::new();
    w.write(w.doc("a.txt"), "one");
    w.write(w.doc("b.txt"), "two");
    w.setup();
    flip(&w.set().file_path("Documents", "b.txt"));
    let bad = w.stored("b.txt");
    assert_ne!(bad.as_deref(), Some("two"));
    let log = w.run();
    assert_eq!((log.outcome, log.repaired, log.changed), (Outcome::Ok, 1, 0));
    assert_eq!((w.stored("a.txt").as_deref(), w.stored("b.txt").as_deref()), (Some("one"), Some("two")));
    assert_eq!(fs::read_to_string(&w.deleted()[0].full_path).ok(), bad);
    assert_eq!(w.run().outcome, Outcome::NoChanges);
}

#[test]
fn the_check_goes_on_where_it_stopped() {
    let w = World::new();
    for i in 0..6 {
        w.write(w.doc(&format!("{i}.txt")), &format!("x{i}"));
    }
    w.setup();
    flip(&w.set().file_path("Documents", "1.txt"));
    // So little time is only enough for one file or none, but it gets around.
    let (mut at, mut repaired) = (String::new(), 0);
    for _ in 0..500 {
        let c = no_cancel();
        let mut e = Engine { pc: &*w.pc, check: std::time::Duration::from_micros(60), checked_to: at, cancel: &c, report: &|_| {} };
        repaired += e.run(&mut w.set(), w.service.target_drive().as_ref(), &w.service.active_folders(), w.now()).repaired;
        at = e.checked_to;
        if repaired > 0 {
            break;
        }
    }
    assert_eq!((repaired, w.stored("1.txt").as_deref()), (1, Some("x1")));
}

#[test]
fn restored_file_is_checked_too() {
    let w = World::new();
    w.write(w.doc("a.txt"), "one");
    w.setup();
    fs::remove_file(w.doc("a.txt")).unwrap();
    let n = AtomicUsize::new(0);
    w.damage(move || n.fetch_add(1, SeqCst) == 0);
    let items = w.service.files_of(&w.set(), Some("Documents")).unwrap();
    let r = block_on(w.service.restore(items.clone(), ConflictMode::KeepExisting));
    assert_eq!((r.complete(), r.restored, w.read("a.txt").as_str()), (true, 1, "one"));
    fs::remove_file(w.doc("a.txt")).unwrap();
    w.damage(|| true);
    assert!(!block_on(w.service.restore(items, ConflictMode::KeepExisting)).complete());
    assert_eq!(fs::read_dir(w.doc("")).unwrap().count(), 0);
}

#[test]
fn clock_far_in_the_future_does_not_empty_the_deleted_files() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    fs::remove_file(w.doc("a.txt")).unwrap();
    w.run();
    w.pass(Duration::days(4000));
    assert_eq!(w.run().purged, 0);
    assert_eq!(w.deleted().len(), 1);
    // If the date is right after all, the next run cleans up.
    assert_eq!(w.run().purged, 1);
}

#[test]
fn full_drive_still_makes_room_after_a_long_break() {
    let w = World::new();
    w.write(w.doc("a.txt"), &"x".repeat(5000));
    w.setup();
    fs::remove_file(w.doc("a.txt")).unwrap();
    w.run();
    w.pass(Duration::days(60));
    w.write(w.doc("b.txt"), "y");
    w.pc.now.lock().unwrap().free = (50 << 20) - 2000;
    let log = w.run();
    assert_eq!((log.outcome, log.purged, log.new), (Outcome::Ok, 1, 1));
}

#[test]
fn backup_taken_over_by_another_pc_is_left_alone() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    let mut set = w.set();
    set.info.owner = Some(Uuid::new_v4());
    set.save_info().unwrap();
    w.write(w.doc("b.txt"), "y");
    assert_eq!(w.run().outcome, Outcome::Gone);
    assert!(!set.file_path("Documents", "b.txt").exists());
    block_on(w.service.switch_drive("uuid:E")).unwrap();
    assert_ne!(set.root, w.set().root);
    assert_eq!(w.stored("b.txt").as_deref(), Some("y"));
}

#[test]
fn takeover_during_a_run_is_respected() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    let other = Uuid::new_v4();
    let mine = w.set();
    w.before_check(move |_| {
        let mut m = mine.clone();
        m.info.owner = Some(other);
        m.save_info().unwrap();
    });
    w.write(w.doc("b.txt"), "y");
    assert_eq!(w.run().outcome, Outcome::Gone);
    assert_eq!(BackupSet::find_all(&w.pc.drives())[0].info.owner, Some(other));
}

#[test]
fn folders_that_a_nas_adds_by_itself_are_ignored() {
    let w = World::new();
    w.write(w.doc("sub/a.txt"), "x");
    w.setup();
    w.write(w.set().files_dir().join("Documents/sub/@eaDir/a.txt/small.jpg"), "preview");
    assert_eq!(w.run().outcome, Outcome::NoChanges);
    assert!(w.deleted().is_empty());
}

// ---- Coming back to a new PC

fn new_pc_finds(w: &mut World) -> BackupSet {
    w.new_pc("n");
    let set = block_on(w.service.find_foreign()).remove(0);
    block_on(w.service.adopt(&set, w.service.map_folders(&set.info)));
    set
}

#[test]
fn recovery_without_a_backup_is_never_complete() {
    let mut w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    let set = new_pc_finds(&mut w);
    let (json, away) = (set.root.join("backup.json"), w.pc.drives.join("b.json"));
    fs::rename(&json, &away).unwrap();
    fs::remove_file(set.root.join("backup.json.bak")).unwrap();
    let r = block_on(w.service.recover());
    assert_eq!((r.complete(), w.service.config().recovering, w.service.config().setup_done), (false, true, false));
    assert!(!block_on(w.service.finish_recovery(Some(&r))));
    fs::rename(&away, &json).unwrap();
    block_on(w.service.refresh());
    assert!(block_on(w.service.recover()).complete());
    assert_eq!(w.read("a.txt"), "x");
}

#[test]
fn files_that_could_not_come_back_are_not_taken_for_deleted() {
    if !keeps_permissions() {
        return;
    }
    let mut w = World::new();
    w.write(w.doc("a.txt"), "one");
    w.write(w.doc("sub/b.txt"), "two");
    w.setup();
    let set = new_pc_finds(&mut w);
    let b = set.file_path("Documents", "sub/b.txt");
    chmod(&b, 0);
    let r = block_on(w.service.recover());
    chmod(&b, 0o600);
    assert!(!r.complete());
    assert!(block_on(w.service.finish_recovery(Some(&r))));
    assert_eq!(w.set().info.waiting, ["Documents\\sub\\b.txt"], "written like the Windows version does");
    for _ in 0..3 {
        w.pass(Duration::days(20));
        assert_eq!(w.run().deleted, 0);
    }
    assert_eq!(w.stored("sub/b.txt").as_deref(), Some("two"));
    // Brought back later and then deleted on purpose: now it counts.
    let items = w.service.files_of(&w.set(), Some("Documents")).unwrap();
    block_on(w.service.restore(items, ConflictMode::KeepExisting));
    w.run();
    fs::remove_file(w.doc("sub/b.txt")).unwrap();
    assert_eq!(w.run().deleted, 1);
}

#[test]
fn newer_version_in_the_backup_is_put_next_to_an_older_file() {
    let mut w = World::new();
    w.write(w.doc("a.txt"), "new in the backup");
    w.write(w.doc("b.txt"), "old in the backup");
    w.setup();
    new_pc_finds(&mut w);
    w.pass(Duration::days(-9));
    w.write(w.doc("a.txt"), "old here");
    w.pass(Duration::days(12));
    w.write(w.doc("b.txt"), "new here");
    let r = block_on(w.service.recover());
    assert_eq!((r.complete(), r.restored, r.kept), (true, 1, 1));
    assert_eq!((w.read("a.txt").as_str(), w.read("a (restored).txt").as_str(), w.read("b.txt").as_str()), ("old here", "new in the backup", "new here"));
    block_on(w.service.fetch_foreign(&w.set()));
    assert_eq!(fs::read_dir(w.doc("")).unwrap().count(), 3);
}

#[test]
fn backup_of_the_windows_version_is_understood() {
    let w = World::new();
    let root = w.pc.drive_path("E").join("Backup/ANNAS-PC");
    w.write(root.join("Dateien/Dokumente/sub/a.txt"), "eins");
    w.write(root.join("Dateien/Projekte/p.txt"), "zwei");
    w.write(root.join("Geloescht/2026-05-30_20-00-00/geloescht/Dokumente/weg.txt"), "drei");
    w.write(
        root.join("backup.json"),
        r#"{ "Version": 1, "Id": "7a0c8c1e-59a3-4f86-9d0a-0a4f3c5b8f11", "Pc": "ANNAS-PC", "Names": "de", "UserProfile": "C:\\Users\\Anna", "Hour": 18, "Manual": false,
        "Owner": "11111111-59a3-4f86-9d0a-0a4f3c5b8f11", "Waiting": [], "LastCompleted": "2026-05-31T18:00:01.1234567+02:00",
        "Folders": [ { "Alias": "Dokumente", "Known": "Documents", "Active": true }, { "Alias": "Projekte", "Path": "C:\\Users\\Anna\\Projekte", "Active": true }, { "Alias": "Fotos", "Path": "D:\\Fotos", "Active": true } ],
        "Programs": [ { "Name": "Firefox", "Id": "Mozilla.Firefox" } ] }"#,
    );
    let set = block_on(w.service.find_foreign()).remove(0);
    let mut map = w.service.map_folders(&set.info);
    assert_eq!(map.iter().map(|f| w.service.needs_place(f)).collect::<Vec<_>>(), [false, false, true]);
    map[2].path = Some(w.pc.home().join("Fotos").to_string_lossy().into());
    block_on(w.service.adopt(&set, map));
    assert!(block_on(w.service.recover()).complete());
    assert_eq!((w.read("sub/a.txt").as_str(), fs::read_to_string(w.pc.home().join("Projekte/p.txt")).unwrap().as_str()), ("eins", "zwei"));
    assert_eq!((w.service.config().hour, w.deleted().len()), (18, 1));
    fs::create_dir_all(w.pc.home().join("Fotos")).unwrap();
    assert_eq!(w.run().outcome, Outcome::NoChanges);
    // Its list of programs is not ours, but it must survive.
    assert!(fs::read_to_string(root.join("backup.json")).unwrap().contains("Mozilla.Firefox"));
    // It keeps its German folder names, whatever language the app uses.
    fs::remove_file(w.doc("sub/a.txt")).unwrap();
    assert_eq!((w.run().deleted, w.deleted().len()), (1, 2));
    assert!(!root.join("Files").exists() && !root.join("Deleted").exists());
}

// ---- What is special about Linux

#[test]
fn permissions_survive_also_on_drives_that_do_not_know_them() {
    let mut w = World::new();
    w.write(w.doc(".ssh/id"), "key");
    w.write(w.doc("go.sh"), "#!/bin/sh");
    w.write(w.doc("a.txt"), "x");
    chmod(&w.doc(".ssh/id"), 0o600);
    chmod(&w.doc(".ssh"), 0o700);
    chmod(&w.doc("go.sh"), 0o755);
    w.setup();
    // exFAT shows the same for every file.
    for f in [".ssh/id", "go.sh", "a.txt"] {
        let _ = fs::set_permissions(w.set().file_path("Documents", f), fs::Permissions::from_mode(0o777));
    }
    new_pc_finds(&mut w);
    assert!(block_on(w.service.recover()).complete());
    assert_eq!([".ssh/id", ".ssh", "go.sh"].map(|f| mode_of(&w.doc(f))), [0o600, 0o700, 0o755]);
    assert_eq!(mode_of(&w.doc("a.txt")) & 0o111, 0);

    // Also when only the permissions changed, and for files deleted since.
    chmod(&w.doc("go.sh"), 0o700);
    assert_eq!(w.run().outcome, Outcome::NoChanges);
    fs::remove_file(w.doc("go.sh")).unwrap();
    w.run();
    let item = w.service.item_of(&w.deleted()[0]).unwrap();
    block_on(w.service.restore(vec![item], ConflictMode::KeepBoth));
    assert_eq!(mode_of(&w.doc("go.sh")), 0o700);
}

#[test]
fn others_cannot_look_into_the_backup() {
    if !keeps_permissions() {
        return;
    }
    let w = World::new();
    w.setup();
    assert_eq!(mode_of(&w.set().root), 0o700);
}

#[test]
fn names_the_drive_cannot_store_come_back_unchanged() {
    let mut w = World::new();
    w.pc.now.lock().unwrap().format = "exfat".into();
    let names = ["Note 12:30?.txt", "sub: x/end.", "already ： there.txt", "normal.txt"];
    for n in names {
        w.write(w.doc(n), n);
    }
    w.setup();
    assert_eq!((w.last().new, w.last().outcome), (4, Outcome::Ok));
    assert!(w.set().files_dir().join("Documents/Note 12：30？.txt").exists());
    assert_eq!(w.run().outcome, Outcome::NoChanges);
    w.pass(Duration::hours(1));
    w.write(w.doc(names[0]), "changed");
    assert_eq!(w.run().changed, 1);
    assert_eq!(w.deleted()[0].rel, names[0]);
    new_pc_finds(&mut w);
    assert!(block_on(w.service.recover()).complete());
    assert_eq!((w.read(names[0]).as_str(), w.read(names[1]).as_str(), w.read(names[2]).as_str()), ("changed", names[1], names[2]));
}

#[test]
fn upper_and_lower_case_are_different_files() {
    let w = World::new();
    w.write(w.doc("List.txt"), "upper");
    w.write(w.doc("list.txt"), "lower");
    w.setup();
    let log = w.last();
    // On exFAT there is room for only one of them; that is said, and the next run does not start over.
    if log.outcome == Outcome::Hint {
        assert_eq!((log.new, log.skipped, log.items[0].reason), (1, 1, SkipReason::Name));
        assert_eq!((w.run().new, w.deleted().len()), (0, 0));
        return;
    }
    assert_eq!((w.stored("List.txt").as_deref(), w.stored("list.txt").as_deref()), (Some("upper"), Some("lower")));
    assert_eq!(w.run().outcome, Outcome::NoChanges);
}

#[test]
fn names_that_are_no_text_are_reported_and_the_rest_is_saved() {
    let w = World::new();
    w.write(w.doc("good.txt"), "x");
    if fs::write(w.doc("").join(std::ffi::OsStr::from_bytes(b"alt\xe4.txt")), "y").is_err() {
        return;
    }
    w.setup();
    let log = w.last();
    assert_eq!((log.outcome, log.new, log.skipped, log.items[0].reason), (Outcome::Hint, 1, 1, SkipReason::Name));
}

#[test]
fn odd_dates_are_copied_only_once() {
    let w = World::new();
    w.setup();
    for (f, t) in [("zero.txt", 0), ("old.txt", -5_000_000_000), ("future.txt", 200_000_000_000)] {
        w.write(w.doc(f), f);
        copy::set_time(&w.doc(f), t, 0).unwrap();
    }
    assert_eq!(w.run().new, 3);
    assert_eq!(w.run().outcome, Outcome::NoChanges);
}

#[test]
fn moving_never_replaces_a_file() {
    let w = World::new();
    let (a, b) = (w.write(w.doc("a"), "1"), w.write(w.doc("b"), "2"));
    assert_eq!(copy::move_new(&a, &b).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!((w.read("a").as_str(), w.read("b").as_str()), ("1", "2"));
}

#[test]
fn file_that_never_rests_is_skipped() {
    let w = World::new();
    w.write(w.doc("db"), "0");
    let f = w.doc("db");
    // Changes while it is being read, every time.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s = stop.clone();
    let t = std::thread::spawn(move || {
        let mut i = 0;
        while !s.load(SeqCst) {
            i += 1;
            let _ = fs::write(&f, format!("{i}"));
        }
    });
    w.setup();
    stop.store(true, SeqCst);
    t.join().unwrap();
    let log = w.last();
    assert!(log.new == 1 || log.items[0].reason == SkipReason::ChangedWhileReading);
}

// ---- One bad thing must not stop everything else

#[test]
fn originals_that_vanish_during_a_run_are_not_called_saved() {
    let w = World::new();
    let own = w.root.join("stick/Photos");
    for i in 0..30 {
        w.write(own.join(format!("{i:02}.jpg")), &format!("x{i}"));
    }
    let mut folders = vec![];
    w.service.add_folder(&mut folders, None, Some(&own));
    let (from, to, n) = (own.clone(), w.root.join("stick/gone"), AtomicUsize::new(0));
    w.before_check(move |_| {
        if n.fetch_add(1, SeqCst) == 5 {
            fs::rename(&from, &to).unwrap();
        }
    });
    w.setup_folders(folders, 20);
    assert_eq!((w.last().outcome, w.last().missing_folders), (Outcome::Hint, vec!["Photos".to_string()]));
    assert!(w.service.last_saved().is_none());
    fs::rename(w.root.join("stick/gone"), &own).unwrap();
    assert_eq!(w.run().outcome, Outcome::Ok);
    assert_eq!(fs::read_dir(w.set().files_dir().join("Photos")).unwrap().count(), 30);
}

#[test]
fn skipped_files_are_listed_even_after_thousands_of_others() {
    let mut log = LogEntry::default();
    for i in 0..3000 {
        log.add(Op::New, "a", &format!("f{i}"), 1, SkipReason::None);
    }
    log.add(Op::Skipped, "a", "important.odt", 1, SkipReason::Denied);
    assert_eq!((log.new, log.skipped, log.items.last().unwrap().file.as_str()), (3000, 1, "important.odt"));
}

#[test]
fn bad_copy_that_cannot_be_replaced_is_reported_until_it_works() {
    let w = World::new();
    w.write(w.doc("a.txt"), "one");
    w.write(w.doc("b.txt"), "two");
    w.setup();
    flip(&w.set().file_path("Documents", "a.txt"));
    flip(&w.set().file_path("Documents", "b.txt"));
    w.damage(|| true);
    for _ in 0..2 {
        assert_eq!((w.run().outcome, w.service.config().skipped_count), (Outcome::Hint, 2));
    }
    w.damage(|| false);
    w.run();
    assert_eq!((w.service.config().skipped_count, w.stored("a.txt").as_deref(), w.stored("b.txt").as_deref()), (0, Some("one"), Some("two")));
}

// ---- Only by hand

#[test]
fn without_the_daily_backup_nothing_runs_by_itself_but_there_is_a_reminder() {
    let mut w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup();
    w.service.set_automatic(false);
    w.write(w.doc("b.txt"), "y");
    let days = |w: &World, n| {
        for _ in 0..n {
            w.pass(Duration::days(1));
            w.tick(false);
        }
    };
    days(&w, 13);
    assert_eq!((w.service.log().len(), w.count(Notice::Reminder)), (1, 0));
    days(&w, 9);
    assert_eq!((w.service.log().len(), w.count(Notice::Reminder)), (1, 1));
    w.start();
    w.tick(false);
    assert!(w.service.config().manual && w.service.log().len() == 1);
    // Plugging the drive in only offers a backup.
    w.plug(&[]);
    w.tick(true);
    w.plug(&["E"]);
    w.tick(true);
    assert_eq!((w.service.log().len(), w.count(Notice::Back)), (1, 1));
    assert_eq!(w.run().new, 1);
    assert!(!w.service.config().reminded);
    w.service.set_automatic(true);
    w.pass(Duration::days(1));
    w.write(w.doc("c.txt"), "z");
    w.tick(false);
    assert_eq!((w.last().new, w.last().trigger), (1, Trigger::CaughtUp));
}

#[test]
fn new_folder_does_not_silence_the_reminder() {
    let w = World::new();
    w.write(w.doc("a.txt"), "x");
    w.setup_with(&[known::DOCUMENTS]);
    w.service.set_automatic(false);
    w.service.edit_folders(|all| w.service.add_folder(all, Some(known::PICTURES), None));
    for _ in 0..16 {
        w.pass(Duration::days(1));
        w.tick(false);
    }
    assert_eq!(w.count(Notice::Reminder), 1);
}

// ---- In the network

#[test]
fn backup_in_the_network_waits_while_away_and_continues_at_home() {
    let w = World::new();
    let root = "smb://nas/Backup".to_string();
    let reach = |on: bool| w.pc.now.lock().unwrap().reachable = if on { vec![root.clone()] } else { vec![] };
    reach(true);
    w.plug(&[]);
    w.write(w.doc("sub/ä ö ü.txt"), "one");
    block_on(w.service.add_place(NetPlace { root: root.clone(), name: "NAS".into(), host: "nas".into() }));
    let mut folders = vec![];
    w.service.add_folder(&mut folders, Some(known::DOCUMENTS), None);
    block_on(w.service.complete_setup(&root, 20, folders, false)).unwrap();
    assert_eq!((w.last().outcome, w.service.net_target().unwrap().name), (Outcome::Ok, "NAS".into()));
    assert_eq!(w.service.config().drive_name, "Backup (NAS)");

    reach(false);
    w.write(w.doc("b.txt"), "two");
    w.pass(Duration::days(1));
    w.tick(false);
    assert_eq!((w.last().outcome, w.last().far), (Outcome::Missing, true));
    w.tick(false);
    w.pass(Duration::minutes(6));
    w.tick(false);
    assert_eq!(w.last().runs, 1);
    reach(true);
    w.tick(false);
    assert_eq!(w.last().outcome, Outcome::Missing);
    // Nobody tells the app, it looks by itself.
    w.pass(Duration::minutes(6));
    w.tick(false);
    assert_eq!((w.last().outcome, w.last().new), (Outcome::Ok, 1));
}

// ---- Random work on the files

/// A tiny generator, so the runs can be repeated.
struct Dice(u64);
impl Dice {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// Afterwards the backup must equal the originals and every version of the last 30 days must still exist.
fn nothing_is_lost(seed: u64) {
    let mut w = World::new();
    if seed % 2 == 0 {
        w.pc.now.lock().unwrap().format = "exfat".into();
    }
    let mut dice = Dice(seed);
    let mut saved: Vec<(String, Time)> = vec![];
    w.setup_with(&[known::DOCUMENTS]);
    // Now and then the drive stores something wrong, right away or later.
    let n = AtomicUsize::new(seed as usize);
    w.damage(move || n.fetch_add(1, SeqCst) % 23 == 7);
    for round in 0..25 {
        w.pass(Duration::minutes(dice.next(5 * 24 * 60) as i64));
        for i in 0..6 {
            let f = if dice.next(3) == 0 { w.doc(&format!("d:{}/f{}.txt", dice.next(3), dice.next(4))) } else { w.doc(&format!("f{}.txt", dice.next(6))) };
            if dice.next(3) == 0 {
                let _ = fs::remove_file(f);
            } else {
                w.write(f, &format!("{round}-{i}-{}", dice.next(1 << 30)));
            }
            w.pass(Duration::minutes(1));
        }
        if dice.next(4) == 0 {
            w.start();
        }
        // A copy can only be repaired while its original is there.
        if dice.next(3) == 0 && w.service.has_target() {
            let set = w.set();
            let mut old: Vec<_> = all(&set).into_iter().filter(|(rel, text)| fs::read_to_string(w.doc(rel)).ok().as_ref() == Some(text)).collect();
            old.sort();
            if !old.is_empty() {
                flip(&set.file_path("Documents", &old[dice.next(old.len() as u64) as usize].0));
            }
        }
        // Stopped in the middle, by the user or by a crash.
        if dice.next(4) == 0 {
            let (after, on) = (dice.next(4) as usize, Rc::new(Cell::new(true)));
            let (s, o) = (Rc::downgrade(&w.service), on.clone());
            w.service.on_progress(move || {
                if let Some(s) = s.upgrade().filter(|s| o.get() && s.progress().is_some_and(|p| p.done >= after)) {
                    s.cancel();
                }
            });
            w.run();
            on.set(false);
            if dice.next(2) == 0 {
                w.service.edit(|c| c.run_active = true);
                w.service.save();
                w.start();
            }
        }
        let log = w.run();
        assert!(matches!(log.outcome, Outcome::Ok | Outcome::NoChanges), "seed {seed} round {round}: {:?} {:?} {:?}", log.outcome, log.error, log.items);
        let original: std::collections::BTreeMap<_, _> = scan::scan(&w.doc(""), &no_cancel(), &|_| false).files.into_keys().map(|r| (r.clone(), w.read(&r))).collect();
        let backup = all(&w.set());
        assert_eq!(original, backup, "seed {seed} round {round}");
        saved.extend(original.into_values().map(|t| (t, w.now())));
        let mut have: std::collections::HashSet<String> = backup.into_values().collect();
        have.extend(w.deleted().iter().filter_map(|d| fs::read(&d.full_path).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()));
        for (text, at) in &saved {
            assert!(w.now() - *at >= Duration::days(30) || have.contains(text), "seed {seed} round {round}: lost {text}");
        }
    }
}

fn all(set: &BackupSet) -> std::collections::BTreeMap<String, String> {
    let files = set.stored("Documents", &no_cancel()).unwrap();
    files.into_keys().map(|r| (r.clone(), String::from_utf8_lossy(&fs::read(set.file_path("Documents", &r)).unwrap()).into_owned())).collect()
}

#[test]
fn nothing_is_ever_lost_1() { nothing_is_lost(1) }
#[test]
fn nothing_is_ever_lost_2() { nothing_is_lost(2) }
#[test]
fn nothing_is_ever_lost_3() { nothing_is_lost(3) }
#[test]
fn nothing_is_ever_lost_4() { nothing_is_lost(4) }
