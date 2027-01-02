#![allow(dead_code)]
use backup_core::copy::BEFORE_CHECK;
use backup_core::models::*;
use backup_core::paths::{Access, DriveEntry, DriveKind, Pc};
use backup_core::service::{BackupService, Notice};
use backup_core::{BackupSet, Cancel};
use chrono::{Duration, Local, TimeZone};
use futures_lite::future::block_on;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub struct Fake {
    pub home: String,
    pub free: u64,
    pub format: String,
    pub plugged: Vec<String>,
    pub reachable: Vec<String>,
}
pub struct FakePc {
    pub root: PathBuf,
    pub drives: PathBuf,
    pub now: Mutex<Fake>,
}
impl FakePc {
    pub fn drive_path(&self, l: &str) -> PathBuf {
        self.drives.join(format!("drive{l}"))
    }
    fn entry(&self, root: PathBuf, id: String, label: String, kind: DriveKind) -> DriveEntry {
        let f = self.now.lock().unwrap();
        DriveEntry { root, id, label, kind, format: f.format.clone(), size: 1 << 41, free: f.free, disks: vec![], access: Access::Ok }
    }
}
impl Pc for FakePc {
    fn name(&self) -> String {
        "TEST-PC".into()
    }
    fn home(&self) -> PathBuf {
        self.root.join(&self.now.lock().unwrap().home)
    }
    fn known_path(&self, kind: &str) -> PathBuf {
        if kind == known::REST { self.home() } else { self.home().join(kind) }
    }
    fn drives(&self) -> Vec<DriveEntry> {
        let p = self.now.lock().unwrap().plugged.clone();
        p.iter().map(|l| self.entry(self.drive_path(l), format!("uuid:{l}"), format!("Drive {l}"), DriveKind::External)).collect()
    }
    fn has_unformatted(&self) -> bool {
        false
    }
    fn share(&self, p: &NetPlace) -> Option<DriveEntry> {
        let there = self.now.lock().unwrap().reachable.contains(&p.root);
        there.then(|| self.entry(self.drive_path("N"), p.root.clone(), "Backup".into(), DriveKind::Network))
    }
    fn disks_of(&self, _: &Path) -> Vec<String> {
        vec![]
    }
}

/// A small PC with folders, a pluggable drive and a clock, all below a temporary folder.
pub struct World {
    pub root: PathBuf,
    pub pc: Arc<FakePc>,
    pub clock: Rc<RefCell<Time>>,
    pub service: Rc<BackupService>,
    pub notices: Rc<RefCell<Vec<Notice>>>,
    install: usize,
}

pub fn no_cancel() -> Cancel {
    Arc::new(false.into())
}

impl World {
    pub fn new() -> Self {
        let name = format!("backup-test-{}", uuid::Uuid::new_v4().simple());
        let root = std::env::temp_dir().join(&name);
        // BACKUP_TEST_DRIVES puts the backups on another file system, BACKUP_TEST_FORMAT says which.
        let drives = std::env::var_os("BACKUP_TEST_DRIVES").map(|d| PathBuf::from(d).join(&name)).unwrap_or_else(|| root.clone());
        let format = std::env::var("BACKUP_TEST_FORMAT").unwrap_or("ext4".into());
        let pc = Arc::new(FakePc { root: root.clone(), drives, now: Mutex::new(Fake { home: "home".into(), free: 1 << 40, format, plugged: vec!["E".into()], reachable: vec![] }) });
        for k in known::ALL {
            fs::create_dir_all(pc.known_path(k)).unwrap();
        }
        for d in ["E", "F", "N"] {
            fs::create_dir_all(pc.drive_path(d)).unwrap();
        }
        let clock = Rc::new(RefCell::new(Local.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap().fixed_offset()));
        let notices = Rc::new(RefCell::new(vec![]));
        let service = Self::begin(&root, &pc, &clock, &notices, 0);
        Self { root, pc, clock, service, notices, install: 0 }
    }

    fn begin(root: &Path, pc: &Arc<FakePc>, clock: &Rc<RefCell<Time>>, notices: &Rc<RefCell<Vec<Notice>>>, install: usize) -> Rc<BackupService> {
        let c = clock.clone();
        let s = BackupService::new(pc.clone(), &root.join(format!("data{install}")), Box::new(move || *c.borrow()));
        let n = notices.clone();
        s.on_notice(move |x, _| n.borrow_mut().push(x));
        s
    }

    /// Starts the app (again), reading its settings from disk.
    pub fn start(&mut self) {
        self.service = Self::begin(&self.root, &self.pc, &self.clock, &self.notices, self.install);
    }

    /// New system disk: files and settings are gone, only the backup drive survives.
    pub fn new_pc(&mut self, home: &str) {
        fs::remove_dir_all(self.pc.home()).unwrap();
        self.pc.now.lock().unwrap().home = home.into();
        self.install += 1;
        for k in known::ALL {
            fs::create_dir_all(self.pc.known_path(k)).unwrap();
        }
        self.start();
    }

    pub fn setup(&self) {
        self.setup_with(&[known::DOCUMENTS, known::PICTURES]);
    }
    pub fn setup_with(&self, kinds: &[&str]) {
        let mut folders = vec![];
        for k in kinds {
            self.service.add_folder(&mut folders, Some(k), None);
        }
        self.setup_folders(folders, 20);
    }
    pub fn setup_folders(&self, folders: Vec<FolderRef>, hour: u32) {
        block_on(self.service.complete_setup("uuid:E", hour, folders, false)).unwrap();
    }

    pub fn doc(&self, rel: &str) -> PathBuf {
        let d = self.pc.known_path(known::DOCUMENTS);
        if rel.is_empty() { d } else { d.join(rel) }
    }
    pub fn write(&self, path: impl AsRef<Path>, text: &str) -> PathBuf {
        let path = path.as_ref();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        // Distinct times, independent of how fast the test runs.
        backup_core::copy::set_time(path, self.now().timestamp() - 10, 0).unwrap();
        path.into()
    }
    pub fn now(&self) -> Time {
        *self.clock.borrow()
    }
    pub fn pass(&self, d: Duration) {
        *self.clock.borrow_mut() += d;
    }
    pub fn run(&self) -> LogEntry {
        self.pass(Duration::minutes(1));
        block_on(self.service.run(Trigger::Manual));
        self.last()
    }
    pub fn tick(&self, changed: bool) {
        block_on(self.service.tick(changed));
    }
    pub fn last(&self) -> LogEntry {
        self.service.log()[0].clone()
    }
    pub fn set(&self) -> BackupSet {
        self.service.target().expect("no backup")
    }
    pub fn stored(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.set().file_path("Documents", rel)).ok()
    }
    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.doc(rel)).unwrap_or_else(|_| "(missing)".into())
    }
    pub fn plug(&self, d: &[&str]) {
        self.pc.now.lock().unwrap().plugged = d.iter().map(|s| s.to_string()).collect();
    }
    pub fn deleted(&self) -> Vec<backup_core::DeletedFile> {
        self.set().deleted(&no_cancel())
    }
    pub fn count(&self, n: Notice) -> usize {
        self.notices.borrow().iter().filter(|x| **x == n).count()
    }

    /// Plays a drive that stores something else than it was given.
    pub fn damage(&self, now: impl Fn() -> bool + Send + Sync + 'static) {
        self.before_check(move |p| {
            if now() {
                flip(p)
            }
        });
    }
    /// Called with every written file before it is checked, in the middle of the run.
    pub fn before_check(&self, f: impl Fn(&Path) + Send + Sync + 'static) {
        let f = Arc::new(f);
        let mut all = BEFORE_CHECK.lock().unwrap();
        let all = all.get_or_insert_with(HashMap::new);
        all.insert(self.pc.drives.clone(), f.clone());
        all.insert(self.root.clone(), f);
    }
}

/// Changes one byte but neither size nor date.
pub fn flip(path: &Path) {
    use std::os::unix::fs::MetadataExt;
    let date = fs::metadata(path).unwrap();
    let mut b = fs::read(path).unwrap();
    if b.is_empty() {
        return;
    }
    let i = b.len() / 2;
    b[i] ^= 4;
    fs::write(path, b).unwrap();
    backup_core::copy::set_time(path, date.mtime(), date.mtime_nsec()).unwrap();
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(m) = BEFORE_CHECK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            m.remove(&self.root);
            m.remove(&self.pc.drives);
        }
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.pc.drives);
    }
}
