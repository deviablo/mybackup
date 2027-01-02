use crate::copy;
use crate::engine::Engine;
use crate::models::*;
use crate::paths::{is_inside, normalize, real, rest_covers, DriveEntry, DriveKind, Pc};
use crate::restore::{self, ConflictMode, RestoreItem, RestoreResult};
use crate::set::{clean_name, same_name, BackupSet, DeletedFile};
use crate::words::{self, t};
use crate::{schedule, Cancel};
use blocking::unblock;
use chrono::{Duration, Local};
use std::cell::{Ref, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice { DriveMissing, Interrupted, Full, Hint, Error, FirstDone, Reminder, Back }

#[derive(Clone, Debug, PartialEq)]
pub enum DriveBlock { HoldsSource(String), SameDisk, ReadOnly, Denied }

#[derive(Clone, Debug, PartialEq)]
pub enum FolderBlock { AlreadyIncluded(String), OnBackupDrive, WholeDrive, System, OddName }

/// Without a daily backup the user is reminded after this time.
pub fn remind_after() -> Duration {
    Duration::days(14)
}
fn look_again() -> Duration {
    Duration::minutes(5)
}

#[derive(Default)]
struct State {
    target: Option<BackupSet>,
    drives: Vec<DriveEntry>,
    unformatted: bool,
    running: bool,
    busy: bool,
    progress: Option<RunProgress>,
    cancel: Option<Cancel>,
    shutdown: bool,
    missing_told: bool,
    not_before: Option<Time>,
    look_at: Option<Time>,
}

type Listener = Rc<dyn Fn()>;
type NoticeListener = Rc<dyn Fn(Notice, &LogEntry)>;
type Clock = Box<dyn Fn() -> Time>;

/// Decides when to back up and remembers how it went. Lives on one thread (that of the window); file work runs in the background.
pub struct BackupService {
    pc: Arc<dyn Pc>,
    clock: Clock,
    config_path: PathBuf,
    log_path: PathBuf,
    config: RefCell<AppConfig>,
    log: RefCell<Vec<LogEntry>>,
    st: RefCell<State>,
    changed: RefCell<Vec<Listener>>,
    progressed: RefCell<Vec<Listener>>,
    notified: RefCell<Vec<NoticeListener>>,
}

fn new_cancel() -> Cancel {
    Arc::new(false.into())
}

pub fn system_clock() -> Clock {
    Box::new(|| Local::now().fixed_offset())
}

pub fn display_name(d: &DriveEntry) -> String {
    match d.kind {
        DriveKind::Network => d.label.clone(),
        _ if !d.label.is_empty() => d.label.clone(),
        DriveKind::UsbStick => t("USB stick"),
        DriveKind::External => t("External drive"),
        DriveKind::Internal => t("Hard drive"),
    }
}

/// A path from another PC below the user folder of that time, seen from there. Understands paths of Windows.
fn below_home(path: &str, home: &str) -> Option<String> {
    let windows = home.contains('\\');
    let (p, h) = if windows { (path.replace('\\', "/"), home.replace('\\', "/")) } else { (path.to_string(), home.to_string()) };
    let h = h.trim_end_matches('/');
    if h.len() < 3 {
        return None;
    }
    let head = p.get(..h.len())?;
    let same = if windows { head.to_lowercase() == h.to_lowercase() } else { head == h };
    p[h.len()..].strip_prefix('/').filter(|r| same && !r.split('/').any(|x| x == "..")).map(str::to_string)
}

impl BackupService {
    pub fn new(pc: Arc<dyn Pc>, data_dir: &Path, clock: Clock) -> Rc<Self> {
        use std::os::unix::fs::DirBuilderExt;
        // The settings tell which files there are, so they are nobody else's business.
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(data_dir);
        let (config_path, log_path) = (data_dir.join("config.json"), data_dir.join("log.json"));
        let s = Rc::new(Self {
            config: RefCell::new(read_json(&config_path).unwrap_or_default()),
            log: RefCell::new(read_json(&log_path).unwrap_or_default()),
            pc, clock, config_path, log_path,
            st: Default::default(), changed: Default::default(), progressed: Default::default(), notified: Default::default(),
        });
        if s.config().run_active {
            // The PC was switched off or the app ended in the middle of a run.
            s.edit(|c| {
                c.run_active = false;
                c.pending = true;
                c.last_state = RunState::Interrupted;
            });
            let drive = s.config().drive_name.clone();
            s.add_log(LogEntry { outcome: Outcome::Interrupted, trigger: Trigger::Scheduled, drive, ..LogEntry::at(s.now()) });
            s.save();
        }
        s
    }

    pub fn pc(&self) -> &Arc<dyn Pc> {
        &self.pc
    }
    pub fn config(&self) -> Ref<'_, AppConfig> {
        self.config.borrow()
    }
    pub fn edit<T>(&self, f: impl FnOnce(&mut AppConfig) -> T) -> T {
        f(&mut self.config.borrow_mut())
    }
    pub fn log(&self) -> Ref<'_, Vec<LogEntry>> {
        self.log.borrow()
    }
    pub fn now(&self) -> Time {
        (self.clock)()
    }
    pub fn target(&self) -> Option<BackupSet> {
        self.st.borrow().target.clone()
    }
    pub fn has_target(&self) -> bool {
        self.st.borrow().target.is_some()
    }
    pub fn drives(&self) -> Vec<DriveEntry> {
        self.st.borrow().drives.clone()
    }
    /// A drive is connected that has to be formatted first.
    pub fn unformatted(&self) -> bool {
        self.st.borrow().unformatted
    }
    pub fn running(&self) -> bool {
        self.st.borrow().running
    }
    /// A restore or similar is using the backup.
    pub fn busy(&self) -> bool {
        self.st.borrow().busy
    }
    pub fn progress(&self) -> Option<RunProgress> {
        self.st.borrow().progress.clone()
    }
    pub fn target_drive(&self) -> Option<DriveEntry> {
        let st = self.st.borrow();
        let root = &st.target.as_ref()?.drive_root;
        st.drives.iter().find(|d| d.root == *root).cloned()
    }
    /// The backup drive is connected, but the backup on it was deleted or moved.
    pub fn empty_drive(&self) -> Option<DriveEntry> {
        let (st, c) = (self.st.borrow(), self.config());
        if st.target.is_some() || c.backup_id.is_none() {
            return None;
        }
        st.drives.iter().find(|d| d.id == c.drive_id).cloned()
    }
    pub fn active_folders(&self) -> Vec<FolderRef> {
        self.config().folders.iter().filter(|f| f.active).cloned().collect()
    }
    /// Set if the backup lives in the network.
    pub fn net_target(&self) -> Option<NetPlace> {
        let c = self.config();
        c.network.iter().find(|n| n.root == c.drive_id).cloned()
    }
    /// When the folder that waits longest was saved, or None if one never was.
    pub fn last_saved(&self) -> Option<Time> {
        let all: Option<Vec<Time>> = self.active_folders().iter().map(|f| self.saved_at(f)).collect();
        all?.into_iter().min()
    }

    pub fn on_changed(&self, f: impl Fn() + 'static) {
        self.changed.borrow_mut().push(Rc::new(f));
    }
    pub fn on_progress(&self, f: impl Fn() + 'static) {
        self.progressed.borrow_mut().push(Rc::new(f));
    }
    pub fn on_notice(&self, f: impl Fn(Notice, &LogEntry) + 'static) {
        self.notified.borrow_mut().push(Rc::new(f));
    }
    fn raise(&self) {
        let all = self.changed.borrow().clone();
        all.iter().for_each(|f| f());
    }
    fn notify(&self, n: Notice, e: &LogEntry) {
        let all = self.notified.borrow().clone();
        all.iter().for_each(|f| f(n, e));
    }
    fn set_progress(&self, p: RunProgress) {
        self.st.borrow_mut().progress = Some(p);
        let all = self.progressed.borrow().clone();
        all.iter().for_each(|f| f());
    }

    /// A full system disk must not stop the backup; the settings stay in memory and are written the next time.
    pub fn save(&self) {
        let _ = write_json(&self.config_path, &*self.config());
    }

    // ---- Drives

    fn all_drives(pc: &Arc<dyn Pc>, places: &[NetPlace]) -> Vec<DriveEntry> {
        // Devices that are off take a while to answer, so ask all at once.
        let far: Vec<_> = places
            .iter()
            .cloned()
            .map(|p| {
                let pc = pc.clone();
                std::thread::spawn(move || pc.share(&p).map(|d| DriveEntry { label: format!("{} ({})", d.label, p.name), ..d }))
            })
            .collect();
        let mut all = pc.drives();
        all.extend(far.into_iter().filter_map(|h| h.join().ok().flatten()));
        all
    }

    /// False once another PC took the backup over. While that is happening here, the note may still name the old one.
    fn is_mine(s: &BackupSet, install: Uuid, recovering: bool) -> bool {
        recovering || s.info.owner.is_none_or(|o| o == install)
    }

    pub async fn refresh(&self) {
        self.look(false).await
    }

    async fn look(&self, mount: bool) {
        let (id, places, install, recovering, drive_id) = {
            let c = self.config();
            (c.backup_id, c.network.clone(), c.install, c.recovering, c.drive_id.clone())
        };
        let pc = self.pc.clone();
        let (drives, target, raw) = unblock(move || {
            let find = |d: &[DriveEntry]| id.and_then(|id| BackupSet::find_all(d).into_iter().find(|s| s.info.id == id && Self::is_mine(s, install, recovering)));
            let mut d = Self::all_drives(&pc, &places);
            let mut target = find(&d);
            // Built-in drives are often only mounted when somebody clicks on them.
            if mount && target.is_none() && drive_id.starts_with("uuid:") && d.iter().all(|x| x.id != drive_id) && pc.mount(&drive_id) {
                d = Self::all_drives(&pc, &places);
                target = find(&d);
            }
            (d, target, pc.has_unformatted())
        })
        .await;
        {
            let mut st = self.st.borrow_mut();
            st.unformatted = raw;
            // Meanwhile another backup was chosen; its own search is under way.
            if self.config().backup_id != id {
                return;
            }
            st.drives = drives;
            if !(st.running && st.target.is_some()) {
                st.target = target;
            }
        }
        if let Some(d) = self.target_drive() {
            self.edit(|c| (c.drive_name, c.drive_id) = (display_name(&d), d.id));
        }
        self.raise();
    }

    /// Remembers a place in the network, so it is looked for from now on.
    pub async fn add_place(&self, place: NetPlace) {
        self.edit(|c| {
            c.network.retain(|n| n.root != place.root);
            c.network.push(place);
        });
        self.save();
        self.refresh().await;
    }

    /// A backup on the same physical disk would be lost together with the originals.
    pub fn check_drive(&self, d: &DriveEntry, folders: &[FolderRef]) -> Option<DriveBlock> {
        let on = |p: &Path| self.pc.disks_of(p).iter().any(|x| d.disks.contains(x));
        for f in folders {
            let Some(p) = f.resolve(&*self.pc) else { continue };
            if is_inside(&real(&p), &real(&d.root)) {
                return Some(DriveBlock::HoldsSource(f.alias.clone()));
            }
            if on(&p) {
                return Some(DriveBlock::SameDisk);
            }
        }
        if on(Path::new("/")) {
            return Some(DriveBlock::SameDisk);
        }
        match d.access {
            crate::paths::Access::Ok => None,
            crate::paths::Access::ReadOnly => Some(DriveBlock::ReadOnly),
            crate::paths::Access::Denied => Some(DriveBlock::Denied),
        }
    }

    // ---- Folders

    pub fn check_folder(&self, path: &Path, folders: &[FolderRef], target_root: Option<&Path>) -> Option<FolderBlock> {
        const SYSTEM: [&str; 16] = ["/usr", "/etc", "/var", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/dev", "/proc", "/sys", "/snap", "/opt", "/nix", "/tmp", "/efi"];
        let path = normalize(path);
        if path.to_str().is_none() {
            return Some(FolderBlock::OddName);
        }
        if ["/", "/home", "/media", "/run/media", "/mnt"].iter().any(|p| path == Path::new(p)) || self.st.borrow().drives.iter().any(|d| d.root == path) {
            return Some(FolderBlock::WholeDrive);
        }
        if target_root.is_some_and(|t| is_inside(&real(&path), &real(t))) {
            return Some(FolderBlock::OnBackupDrive);
        }
        // On some systems the home folders themselves are below /var.
        if SYSTEM.iter().any(|s| path.starts_with(s)) && !path.starts_with(self.pc.home().parent().unwrap_or(Path::new("/nowhere"))) || path.starts_with("/run") && !path.starts_with("/run/media") {
            return Some(FolderBlock::System);
        }
        folders
            .iter()
            .filter(|f| f.active)
            .find(|f| {
                f.resolve(&*self.pc).is_some_and(|p| if f.is_rest() { rest_covers(&path, &p) } else { is_inside(&path, &p) && !crate::linux::mount_between(&p, &path) })
            })
            .map(|f| FolderBlock::AlreadyIncluded(f.alias.clone()))
    }

    /// Adds a folder to `all`. Own folders inside it are dropped, they are covered now.
    pub fn add_folder(&self, all: &mut Vec<FolderRef>, known: Option<&str>, path: Option<&Path>) -> FolderRef {
        let path = path.map(normalize);
        let target = known.map(|k| self.pc.known_path(k)).or(path.clone()).unwrap_or_default();
        let rest = known == Some(known::REST);
        if known.is_none() || rest {
            let inner: Vec<String> = all
                .iter()
                .filter(|f| f.active && f.known.is_none())
                .filter(|f| f.path.as_ref().is_some_and(|p| if rest { rest_covers(Path::new(p), &target) } else { is_inside(Path::new(p), &target) }))
                .map(|f| f.alias.clone())
                .collect();
            inner.iter().for_each(|a| self.deactivate(all, a));
        }
        let text = path.as_ref().map(|p| p.to_string_lossy().into_owned());
        if let Some(back) = all.iter_mut().find(|f| !f.active && f.known.as_deref() == known && (known.is_some() || f.path == text)) {
            back.active = true;
            return back.clone();
        }
        let name = match known {
            Some(k) => known::default_alias(k),
            None => clean_name(&target.file_name().unwrap_or_default().to_string_lossy(), "Folder"),
        };
        let mut alias = name.clone();
        let mut i = 2;
        while all.iter().any(|f| same_name(&f.alias, &alias)) {
            alias = format!("{name} ({i})");
            i += 1;
        }
        let added = FolderRef { alias, known: known.map(str::to_string), path: text, active: true };
        all.push(added.clone());
        added
    }

    pub fn deactivate(&self, all: &mut Vec<FolderRef>, alias: &str) {
        // Remembered once something was saved, so deleted files can still be restored to their place.
        if self.config().setup_done {
            all.iter_mut().filter(|f| f.alias == alias).for_each(|f| f.active = false);
        } else {
            all.retain(|f| f.alias != alias);
        }
        let start = format!("{alias}/");
        self.edit(|c| {
            c.missing_folders.retain(|m| m != alias);
            let before = c.skipped_files.len();
            c.skipped_files.retain(|s| !s.starts_with(&start));
            c.skipped_count = c.skipped_count.saturating_sub(before - c.skipped_files.len());
        });
    }

    pub fn edit_folders<T>(&self, f: impl FnOnce(&mut Vec<FolderRef>) -> T) -> T {
        let mut all = self.config().folders.clone();
        let r = f(&mut all);
        self.edit(|c| c.folders = all);
        r
    }

    pub fn saved_at(&self, f: &FolderRef) -> Option<Time> {
        self.config().saved.get(&self.saved_key(&f.alias)).copied()
    }
    fn saved_key(&self, alias: &str) -> String {
        format!("{}|{alias}", self.config().backup_id.unwrap_or_default())
    }

    fn next_due(&self, hour: u32) -> Option<Time> {
        Some(schedule::next(hour, self.now().to_utc(), &Local).with_timezone(&Local).fixed_offset())
    }

    pub fn set_hour(&self, hour: u32) {
        let due = self.next_due(hour);
        self.edit(|c| (c.hour, c.next_due) = (hour, due));
        self.save();
        self.raise();
    }

    /// Switches the daily backup on or off. Off means the user starts every one.
    pub fn set_automatic(&self, on: bool) {
        let due = self.next_due(self.config().hour);
        self.edit(|c| {
            c.manual = !on;
            c.reminded = false;
            if on {
                c.next_due = due;
            } else if c.last_state != RunState::Interrupted {
                c.pending = false;
            }
        });
        self.save();
        self.raise();
    }

    // ---- Setup

    pub async fn complete_setup(&self, drive_id: &str, hour: u32, folders: Vec<FolderRef>, manual: bool) -> std::io::Result<()> {
        self.edit(|c| (c.folders, c.hour, c.manual) = (folders, hour, manual));
        self.use_drive(drive_id).await?;
        let due = self.next_due(hour);
        self.edit(|c| (c.setup_done, c.next_due) = (true, due));
        self.save();
        self.raise();
        self.run(Trigger::First).await;
        Ok(())
    }

    pub async fn switch_drive(&self, drive_id: &str) -> std::io::Result<()> {
        if self.running() || self.busy() {
            return Ok(());
        }
        self.use_drive(drive_id).await?;
        self.save();
        self.raise();
        self.run(Trigger::Manual).await;
        Ok(())
    }

    async fn use_drive(&self, drive_id: &str) -> std::io::Result<()> {
        let (own, places, install) = {
            let c = self.config();
            (c.own_ids.clone(), c.network.clone(), c.install)
        };
        let (pc, info, wanted) = (self.pc.clone(), self.new_info(), drive_id.to_string());
        let set = unblock(move || {
            let drive = Self::all_drives(&pc, &places).into_iter().find(|d| d.id == wanted).ok_or(std::io::ErrorKind::NotFound)?;
            match BackupSet::find_all(std::slice::from_ref(&drive)).into_iter().find(|s| own.contains(&s.info.id) && Self::is_mine(s, install, false)) {
                Some(s) => Ok(s),
                None => BackupSet::create(&drive, info),
            }
        })
        .await?;
        self.select(set.info.id);
        self.edit(|c| {
            c.last_state = RunState::None;
            c.pending = false;
            c.skipped_count = 0;
            c.skipped_files.clear();
            c.missing_folders.clear();
        });
        self.st.borrow_mut().missing_told = false;
        self.refresh().await;
        Ok(())
    }

    fn select(&self, id: Uuid) {
        self.edit(|c| {
            c.backup_id = Some(id);
            if !c.own_ids.contains(&id) {
                c.own_ids.push(id);
            }
        });
    }

    fn new_info(&self) -> BackupInfo {
        let c = self.config();
        BackupInfo {
            pc: self.pc.name(), user_profile: self.pc.home().to_string_lossy().into_owned(), hour: c.hour, manual: c.manual, owner: Some(c.install), folders: c.folders.clone(),
            names: if words::german() { "de" } else { "en" }.into(), ..Default::default()
        }
    }

    // ---- Running

    /// Called regularly and whenever drives come or go.
    pub async fn tick(&self, drives_changed: bool) {
        if !self.config().setup_done || self.running() || self.busy() || self.st.borrow().shutdown {
            if drives_changed {
                self.refresh().await;
            }
            return;
        }
        let now = self.now();
        let mut trigger = if self.config().last_state == RunState::Interrupted { Trigger::Resumed } else { Trigger::CaughtUp };
        let mut due = false;
        let hour = self.config().hour;
        // The clock was wrong for a while: without this, the next backup could be years away.
        if self.config().next_due.is_none_or(|n| n - now > Duration::hours(26)) {
            let next = self.next_due(hour);
            self.edit(|c| c.next_due = next);
            self.save();
        }
        let planned = self.config().next_due.unwrap_or(now);
        if now >= planned {
            if now - planned < Duration::minutes(10) {
                trigger = Trigger::Scheduled;
            }
            let next = self.next_due(hour);
            self.edit(|c| c.next_due = next);
            if self.config().manual {
                self.remind();
            } else {
                due = true;
                self.edit(|c| c.pending = true);
            }
            self.save();
        }
        let look_at = self.st.borrow().look_at;
        if drives_changed {
            let gone = !self.has_target();
            self.st.borrow_mut().not_before = None;
            self.refresh().await;
            let (manual, pending) = (self.config().manual, self.config().pending);
            if let Some(t) = self.last_saved().filter(|t| gone && self.has_target() && manual && !pending && day(*t) < day(now)) {
                self.notify(Notice::Back, &LogEntry::at(t));
            }
        } else if self.net_target().is_some() && !self.has_target() && look_at.is_none_or(|l| now >= l) {
            // Nobody tells when a device in the network is back.
            self.st.borrow_mut().look_at = Some(now + look_again());
            self.refresh().await;
            if self.has_target() {
                self.st.borrow_mut().missing_told = false;
            }
        } else if let Some(e) = self.empty_drive() {
            // Somebody took the backup out of the trash.
            let id = self.config().backup_id;
            if unblock(move || BackupSet::find_all(&[e]).iter().any(|s| Some(s.info.id) == id)).await {
                self.refresh().await;
            }
        }
        if !self.config().pending || self.st.borrow().not_before.is_some_and(|n| now < n) {
            return;
        }
        // A drive that is known to be missing is only looked for again when one is plugged in.
        if !due && !self.has_target() && !drives_changed && self.st.borrow().missing_told {
            return;
        }
        self.run(trigger).await;
    }

    fn remind(&self) {
        // A folder that was never saved must not silence the reminder.
        let last = self.last_saved().or_else(|| self.active_folders().iter().filter_map(|f| self.saved_at(f)).min()).or_else(|| self.log().last().map(|l| l.from));
        let Some(t) = last.filter(|t| !self.config().reminded && self.now() - *t >= remind_after()) else { return };
        self.edit(|c| c.reminded = true);
        self.notify(Notice::Reminder, &LogEntry::at(t));
    }

    pub async fn run(&self, trigger: Trigger) {
        if self.running() || self.busy() || self.st.borrow().shutdown || !self.config().setup_done || self.active_folders().is_empty() {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            st.running = true;
            st.progress = Some(RunProgress { comparing: true, op: Op::New, file: String::new(), done: 0, total: 0, fraction: 0.0, checking: false });
            st.target = None;
        }
        let resumed = trigger != Trigger::First && matches!(self.config().last_state, RunState::Interrupted | RunState::Cancelled);
        self.do_run(if resumed { Trigger::Resumed } else { trigger }).await;
        {
            let mut st = self.st.borrow_mut();
            st.running = false;
            st.progress = None;
            st.cancel = None;
        }
        self.refresh().await;
    }

    async fn do_run(&self, trigger: Trigger) {
        self.look(true).await;
        let far = self.net_target().is_some();
        let drive_name = self.config().drive_name.clone();
        let Some(mut set) = self.target() else {
            let now = self.now();
            self.st.borrow_mut().look_at = Some(now + look_again());
            self.edit(|c| c.pending = !c.manual || c.last_state == RunState::Interrupted);
            let outcome = if self.empty_drive().is_none() { Outcome::Missing } else { Outcome::Gone };
            let log = self.add_log(LogEntry { outcome, trigger, drive: drive_name, far, ..LogEntry::at(now) });
            self.save();
            let told = std::mem::replace(&mut self.st.borrow_mut().missing_told, true);
            self.st.borrow_mut().running = false;
            if !told {
                self.notify(Notice::DriveMissing, &log);
            }
            return;
        };
        self.edit(|c| c.run_active = true);
        self.save();
        let cancel = new_cancel();
        self.st.borrow_mut().cancel = Some(cancel.clone());
        let (folders, info, drive, now, pc) = (self.active_folders(), self.new_info(), self.target_drive(), self.now(), self.pc.clone());
        // Checking older copies takes a few minutes, which nobody notices when it happens by itself.
        let check = std::time::Duration::from_secs(if matches!(trigger, Trigger::Scheduled | Trigger::CaughtUp) { 300 } else { 10 });
        let key = format!("{}|", self.config().backup_id.unwrap_or_default());
        let checked = self.config().checked.strip_prefix(&key).unwrap_or_default().to_string();
        let work = folders.clone();
        let (mut log, checked) = self
            .in_background(move |report| {
                let begin = |set: &mut BackupSet| {
                    let i = &mut set.info;
                    (i.folders, i.hour, i.manual, i.owner, i.pc, i.user_profile) = (info.folders, info.hour, info.manual, info.owner, info.pc, info.user_profile);
                    set.save_info()
                };
                if let Err(e) = begin(&mut set) {
                    let outcome = if set.is_alive() { Outcome::Error } else { Outcome::Interrupted };
                    return (LogEntry { outcome, error: Some(e.to_string()), ..LogEntry::at(now) }, checked);
                }
                let mut engine = Engine { pc: &*pc, check, checked_to: checked, cancel: &cancel, report };
                let mut l = engine.run(&mut set, drive.as_ref(), &work, now);
                if matches!(l.outcome, Outcome::Ok | Outcome::NoChanges | Outcome::Hint) {
                    if set.is_taken_from(set.info.owner) {
                        l.outcome = Outcome::Gone;
                    } else {
                        set.info.last_completed = Some(now);
                        if let Err(e) = set.save_info() {
                            l.outcome = Outcome::Interrupted;
                            l.error = Some(e.to_string());
                        }
                        set.flush();
                    }
                }
                (l, engine.checked_to)
            })
            .await;
        // The session ends: leave run_active set, the next start continues.
        if self.st.borrow().shutdown && log.outcome == Outcome::Cancelled {
            return;
        }
        self.edit(|c| c.checked = key + &checked);
        log.from = self.now();
        log.at = log.from;
        (log.trigger, log.drive, log.far) = (trigger, drive_name, far);
        self.finish(log, &folders, trigger);
    }

    /// Runs `work` on another thread and hands its progress on here.
    async fn in_background<T: Send + 'static>(&self, work: impl FnOnce(&dyn Fn(RunProgress)) -> T + Send + 'static) -> T {
        let (tx, rx) = async_channel::unbounded();
        let task = unblock(move || {
            work(&|p| {
                let _ = tx.try_send(p);
            })
        });
        while let Ok(mut p) = rx.recv().await {
            // Only the latest counts.
            while let Ok(next) = rx.try_recv() {
                p = next;
            }
            self.set_progress(p);
        }
        task.await
    }

    fn finish(&self, log: LogEntry, folders: &[FolderRef], trigger: Trigger) {
        let now = self.now();
        let before = self.config().last_state;
        let hints = |c: &AppConfig| [c.skipped_files.clone(), c.missing_folders.clone()].concat();
        let old_hints = hints(&self.config());
        let keys: Vec<String> = folders.iter().filter(|f| !log.missing_folders.contains(&f.alias)).map(|f| self.saved_key(&f.alias)).collect();
        self.edit(|c| {
            c.run_active = false;
            match log.outcome {
                Outcome::Ok | Outcome::NoChanges | Outcome::Hint => {
                    c.saved.extend(keys.into_iter().map(|k| (k, now)));
                    c.skipped_files = log.items.iter().filter(|i| i.op == Op::Skipped).take(50).map(|i| format!("{}/{}", i.folder, i.file)).collect();
                    c.skipped_count = log.skipped;
                    c.missing_folders = log.missing_folders.clone();
                    c.last_state = if log.outcome == Outcome::Hint { RunState::Hint } else { RunState::Ok };
                    c.pending = false;
                    c.reminded = false;
                }
                Outcome::Full => (c.last_state, c.pending) = (RunState::Full, false),
                Outcome::Cancelled => (c.last_state, c.pending) = (RunState::Cancelled, false),
                Outcome::Interrupted => (c.last_state, c.pending) = (RunState::Interrupted, true),
                _ => (c.last_state, c.pending) = (RunState::Error, !c.manual),
            }
        });
        {
            let mut st = self.st.borrow_mut();
            match log.outcome {
                Outcome::Ok | Outcome::NoChanges | Outcome::Hint => st.missing_told = false,
                Outcome::Interrupted => (st.missing_told, st.look_at) = (true, Some(now + look_again())),
                Outcome::Full | Outcome::Cancelled => {}
                _ => st.not_before = Some(now + Duration::minutes(10)),
            }
        }
        let log = self.add_log(log);
        self.save();
        let notice = match log.outcome {
            Outcome::Hint if old_hints != hints(&self.config()) => Notice::Hint,
            Outcome::Full if before != RunState::Full => Notice::Full,
            Outcome::Interrupted => Notice::Interrupted,
            Outcome::Error if before != RunState::Error => Notice::Error,
            Outcome::Ok | Outcome::NoChanges if trigger == Trigger::First => Notice::FirstDone,
            _ => return,
        };
        self.notify(notice, &log);
    }

    pub fn cancel(&self) {
        if let Some(c) = &self.st.borrow().cancel {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// The app ends now. A running backup stops cleanly and continues at the next start.
    pub fn shutdown(&self) {
        self.st.borrow_mut().shutdown = true;
        self.cancel();
    }

    fn add_log(&self, e: LogEntry) -> LogEntry {
        let mut log = self.log.borrow_mut();
        // A month without changes should not bury the interesting entries.
        let joins = matches!(e.outcome, Outcome::NoChanges | Outcome::Missing | Outcome::Gone | Outcome::Full)
            && log.first().is_some_and(|l| (l.outcome, l.trigger, &l.drive) == (e.outcome, e.trigger, &e.drive));
        if joins {
            let last = &mut log[0];
            last.runs += 1;
            (last.at, last.unchanged, last.bytes_needed, last.bytes_free) = (e.at, e.unchanged, e.bytes_needed, e.bytes_free);
        } else {
            log.insert(0, e);
        }
        log.truncate(100);
        let _ = write_json(&self.log_path, &*log);
        log[0].clone()
    }

    // ---- Existing backups and restoring

    pub async fn find_foreign(&self) -> Vec<BackupSet> {
        let (own, places) = {
            let c = self.config();
            (c.own_ids.clone(), c.network.clone())
        };
        let pc = self.pc.clone();
        unblock(move || {
            let mut all: Vec<_> = BackupSet::find_all(&Self::all_drives(&pc, &places)).into_iter().filter(|s| !own.contains(&s.info.id) && s.has_files()).collect();
            all.sort_by_key(|s| std::cmp::Reverse(s.info.last_completed));
            all
        })
        .await
    }

    /// Folders of a found backup, with their places on this PC. The backup may come from Windows.
    pub fn map_folders(&self, info: &BackupInfo) -> Vec<FolderRef> {
        info.folders
            .iter()
            .cloned()
            .map(|mut f| {
                if f.known.as_ref().is_some_and(|k| !known::ALL.contains(&k.as_str())) {
                    f.known = None;
                }
                if let (None, Some(p)) = (&f.known, &f.path) {
                    if let Some(rel) = below_home(p, &info.user_profile) {
                        f.path = Some(self.pc.home().join(rel).to_string_lossy().into_owned());
                    }
                }
                f
            })
            .collect()
    }

    /// True if the folder cannot be created where it was, so the user has to pick a new place.
    pub fn needs_place(&self, f: &FolderRef) -> bool {
        if !f.active || f.known.is_some() {
            return false;
        }
        let Some(p) = f.path.as_ref().map(Path::new).filter(|p| p.is_absolute() && p.parent().is_some()) else { return true };
        let near = p.ancestors().find(|a| a.exists()).unwrap_or(Path::new("/"));
        rustix::fs::access(near, rustix::fs::Access::WRITE_OK).is_err()
    }

    /// Continues a found backup on this PC. Until [`Self::recover`] is through, nothing is backed up: empty folders must not look like deleted files.
    pub async fn adopt(&self, set: &BackupSet, folders: Vec<FolderRef>) {
        self.select(set.info.id);
        self.edit(|c| {
            c.folders = folders;
            c.hour = set.info.hour.min(23);
            c.manual = set.info.manual;
            c.recovering = true;
        });
        self.save();
        // From now on the PC it came from leaves it alone. finish_recovery makes sure of it.
        let (mut set, install) = (set.clone(), self.config().install);
        unblock(move || {
            set.info.owner = Some(install);
            let _ = set.save_info();
        })
        .await;
        self.refresh().await;
    }

    pub async fn recover(&self) -> RestoreResult {
        let map = self.config().folders.clone();
        let pc = self.pc.clone();
        let mut result = self.work(move |set| Self::files_in(set, &map, &*pc, None), ConflictMode::KeepNewer).await;
        if result.complete() && !self.finish_recovery(Some(&result)).await {
            result.backup_lost = true;
        }
        result
    }

    /// Ends the recovery, also if some files could not be brought back and the user wants to go on. Those stay in the backup for good.
    /// False if the backup cannot be reached, because then nobody would know which ones they are.
    pub async fn finish_recovery(&self, result: Option<&RestoreResult>) -> bool {
        if !self.has_target() {
            self.refresh().await;
        }
        let Some(mut set) = self.target().filter(|_| !self.running() && !self.busy()) else { return false };
        let complete = result.is_some_and(|r| r.complete());
        let (map, install, pc) = (self.config().folders.clone(), self.config().install, self.pc.clone());
        let done = set.info.last_completed;
        self.set_busy(true);
        let noted = unblock(move || {
            set.info.waiting = if complete {
                vec![]
            } else {
                let Ok(all) = Self::files_in(&set, &map, &*pc, None) else { return false };
                all.into_iter().filter(|i| !copy::exists(&i.target)).map(|i| format!("{}\\{}", i.alias, i.rel.replace('/', "\\"))).collect()
            };
            set.info.owner = Some(install);
            set.save_info().is_ok()
        })
        .await;
        self.set_busy(false);
        if !noted {
            return false;
        }
        let due = self.next_due(self.config().hour);
        let keys: Vec<String> = self.active_folders().iter().map(|f| self.saved_key(&f.alias)).collect();
        self.edit(|c| {
            (c.recovering, c.setup_done, c.pending, c.next_due) = (false, true, false, due);
            if let Some(t) = done {
                c.saved.extend(keys.into_iter().map(|k| (k, t)));
            }
            c.last_state = if done.is_none() { RunState::Interrupted } else { RunState::Ok };
        });
        let mut e = LogEntry { outcome: Outcome::Recovered, trigger: Trigger::Setup, drive: self.config().drive_name.clone(), far: self.net_target().is_some(), ..LogEntry::at(self.now()) };
        for (alias, rel, size) in result.map(|r| r.items.as_slice()).unwrap_or_default() {
            e.add(Op::Recovered, alias, rel, *size, SkipReason::None);
        }
        self.add_log(e);
        self.save();
        self.refresh().await;
        true
    }

    fn set_busy(&self, on: bool) {
        self.st.borrow_mut().busy = on;
        self.raise();
    }

    /// Files of a backup with their places on this PC. `alias` picks one folder, also one that is no longer backed up.
    fn files_in(set: &BackupSet, map: &[FolderRef], pc: &dyn Pc, alias: Option<&str>) -> Result<Vec<RestoreItem>, copy::Fail> {
        let mut list = vec![];
        for f in map.iter().filter(|f| alias.map_or(f.active, |a| f.alias == a)) {
            let Some(root) = f.resolve(pc) else { continue };
            for (rel, meta) in set.stored(&f.alias, &new_cancel())? {
                list.push(RestoreItem { source: set.file_path(&f.alias, &rel), target: root.join(&rel), alias: f.alias.clone(), rel, meta, deleted: None });
            }
        }
        // Every run in the same order, folder by folder.
        list.sort_by(|a, b| a.target.cmp(&b.target));
        Ok(list)
    }

    pub fn files_of(&self, set: &BackupSet, alias: Option<&str>) -> Result<Vec<RestoreItem>, copy::Fail> {
        let map = if Some(set.info.id) == self.config().backup_id { self.config().folders.clone() } else { self.map_folders(&set.info) };
        Self::files_in(set, &map, &*self.pc, alias)
    }

    pub fn item_of(&self, d: &DeletedFile) -> Option<RestoreItem> {
        let root = self.config().folders.iter().find(|f| same_name(&f.alias, &d.alias))?.resolve(&*self.pc)?;
        Some(RestoreItem { alias: d.alias.clone(), rel: d.rel.clone(), source: d.full_path.clone(), target: root.join(&d.rel), meta: d.meta, deleted: Some(d.clone()) })
    }

    /// If a folder no longer exists, bringing back only some of its files would make the rest look deleted.
    /// Then the whole folder is restored. Returns the names of such folders and the number of files that exist in another version.
    pub async fn complete(&self, set: &BackupSet, items: Vec<RestoreItem>) -> Result<(Vec<RestoreItem>, Vec<String>, usize), copy::Fail> {
        let (map, pc, set) = (self.config().folders.clone(), self.pc.clone(), set.clone());
        unblock(move || {
            let mut whole: Vec<String> = vec![];
            for i in &items {
                if !whole.contains(&i.alias) && map.iter().any(|f| f.active && same_name(&f.alias, &i.alias) && f.resolve(&*pc).is_some_and(|p| !p.exists())) {
                    whole.push(i.alias.clone());
                }
            }
            let have: std::collections::HashSet<PathBuf> = items.iter().map(|i| i.target.clone()).collect();
            let mut all = items;
            for a in &whole {
                all.extend(Self::files_in(&set, &map, &*pc, Some(a))?.into_iter().filter(|i| !have.contains(&i.target)));
            }
            let conflicts = all.iter().filter(|i| restore::conflicts(i)).count();
            Ok((all, whole, conflicts))
        })
        .await
    }

    pub async fn restore(&self, items: Vec<RestoreItem>, mode: ConflictMode) -> RestoreResult {
        self.work(move |_| Ok(items), mode).await
    }

    /// Brings files of another backup on the drive to this PC without touching that backup.
    pub async fn fetch_foreign(&self, foreign: &BackupSet) -> RestoreResult {
        let (map, pc, from) = (self.map_folders(&foreign.info), self.pc.clone(), foreign.clone());
        self.work_on(Some(foreign.clone()), move |_| Self::files_in(&from, &map, &*pc, None), ConflictMode::KeepNewer).await
    }

    async fn work(&self, items: impl FnOnce(&BackupSet) -> Result<Vec<RestoreItem>, copy::Fail> + Send + 'static, mode: ConflictMode) -> RestoreResult {
        self.work_on(self.target(), items, mode).await
    }

    async fn work_on(&self, set: Option<BackupSet>, items: impl FnOnce(&BackupSet) -> Result<Vec<RestoreItem>, copy::Fail> + Send + 'static, mode: ConflictMode) -> RestoreResult {
        let Some(set) = set else { return RestoreResult { backup_lost: true, ..Default::default() } };
        if self.running() || self.busy() {
            return RestoreResult { cancelled: true, ..Default::default() };
        }
        let cancel = new_cancel();
        self.st.borrow_mut().cancel = Some(cancel.clone());
        self.set_busy(true);
        let r = self
            .in_background(move |report| match items(&set) {
                Ok(items) => restore::restore(&set, &items, mode, report, &cancel),
                Err(e) => RestoreResult { backup_lost: !set.is_alive(), failed: vec![e.to_string()], ..Default::default() },
            })
            .await;
        {
            let mut st = self.st.borrow_mut();
            (st.busy, st.progress, st.cancel) = (false, None, None);
        }
        self.refresh().await;
        r
    }

    pub async fn delete(&self, dir_in_backup: PathBuf) -> bool {
        if self.running() || self.busy() {
            return false;
        }
        self.set_busy(true);
        // The container may hold folders of the user, so only ever delete a backup or a part of one.
        let ok = unblock(move || BackupSet::is_part_of_backup(&dir_in_backup) && BackupSet::delete_tree(&dir_in_backup).is_ok()).await;
        self.st.borrow_mut().busy = false;
        self.refresh().await;
        ok
    }
}

pub fn day(t: Time) -> chrono::NaiveDate {
    t.with_timezone(&Local).date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_of_another_pc() {
        let b = |p, h| below_home(p, h);
        assert_eq!(b("C:\\Users\\Anna\\Projects\\x", "c:\\users\\anna").as_deref(), Some("Projects/x"));
        assert_eq!(b("D:\\Photos", "C:\\Users\\Anna"), None);
        assert_eq!(b("/home/anna/Projects", "/home/anna").as_deref(), Some("Projects"));
        assert_eq!(b("/home/annabell/x", "/home/anna"), None);
        assert_eq!(b("/home/anna/../root", "/home/anna"), None);
    }
}
