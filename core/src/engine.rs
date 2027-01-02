use crate::copy::{self, CopyResult, Fail};
use crate::models::*;
use crate::paths::{scan_source, DriveEntry, DriveKind, Pc};
use crate::scan::{FileMeta, ScanResult};
use crate::set::{keep_deleted, same_name, BackupSet, DeletedFile};
use crate::{cancelled, Cancel};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use uuid::Uuid;

const RESERVE: u64 = 50 << 20;
const FAT32_LIMIT: u64 = (1 << 32) - 1;
/// Opening, checking and flushing a file takes about as long as copying one megabyte.
pub(crate) const PER_FILE: f64 = (1 << 20) as f64;

pub type Report<'a> = &'a dyn Fn(RunProgress);

struct Step {
    op: Op,
    alias: String,
    rel: String,
    size: u64,
    mode: u32,
    /// Folder with the originals.
    base: PathBuf,
}

impl Step {
    fn source(&self) -> PathBuf {
        self.base.join(&self.rel)
    }
    fn key(&self) -> String {
        format!("{}/{}", self.alias, self.rel)
    }
    fn weight(&self) -> f64 {
        PER_FILE + if self.op == Op::Deleted { 0.0 } else { self.size as f64 }
    }
}

struct Plan {
    steps: Vec<Step>,
    same: Vec<Step>,
    expired: Vec<(PathBuf, Vec<DeletedFile>)>,
    scans: Vec<(String, ScanResult)>,
}

/// Brings a backup up to date. It compares folders afresh on every run and keeps no list of its own,
/// so an interrupted run simply continues: whatever was copied already is unchanged the next time.
pub struct Engine<'a> {
    pub pc: &'a dyn Pc,
    /// Time for comparing older copies with their originals.
    pub check: Duration,
    /// Where the last check stopped.
    pub checked_to: String,
    pub cancel: &'a Cancel,
    pub report: Report<'a>,
}

fn progress(comparing: bool, checking: bool) -> RunProgress {
    RunProgress { comparing, op: Op::New, file: String::new(), done: 0, total: 0, fraction: if checking { 1.0 } else { 0.0 }, checking }
}

/// Cleaning up may fail. That is no reason to stop backing up; the next run tries again.
fn tidy(dir: &Path) -> bool {
    BackupSet::delete_tree(dir).is_ok()
}

fn file_name(rel: &str) -> String {
    rel.rsplit('/').next().unwrap_or(rel).to_string()
}

impl Engine<'_> {
    pub fn run(&mut self, set: &mut BackupSet, drive: Option<&DriveEntry>, folders: &[FolderRef], now: Time) -> LogEntry {
        let mut log = LogEntry::at(now);
        log.outcome = match self.work(set, drive, folders, now, &mut log) {
            Ok(o) => o,
            Err(Fail::Cancelled) => Outcome::Cancelled,
            Err(Fail::TakenOver) => Outcome::Gone,
            Err(e) if e.disk_full() && set.is_alive() => Outcome::Full,
            // Whatever it is: the user has to see that this run failed, and the next one has to happen.
            Err(e) => {
                log.error = Some(e.to_string());
                if set.is_alive() { Outcome::Error } else { Outcome::Interrupted }
            }
        };
        log
    }

    fn work(&mut self, set: &mut BackupSet, drive: Option<&DriveEntry>, folders: &[FolderRef], now: Time, log: &mut LogEntry) -> Result<Outcome, Fail> {
        (self.report)(progress(true, false));
        let drive = drive.ok_or_else(|| Fail::Target(io::ErrorKind::NotFound.into()))?;
        tidy(&set.temp_dir());
        copy::make_dirs(&set.root, &set.temp_dir())?;
        copy::make_dirs(&set.root, &set.files_dir())?;

        let mut plan = self.plan(set, folders, drive, now, log)?;
        log.bytes_needed = plan.steps.iter().filter(|s| matches!(s.op, Op::New | Op::Changed)).map(|s| s.size).sum();
        // A wrong clock must not throw away a month of deleted files at once. After a long break they stay for one more run, unless the space is needed.
        let trusted = set.info.last_completed.is_some_and(|last| now >= last && now - last < keep_deleted());
        if !trusted && (log.bytes_needed == 0 || log.bytes_needed + RESERVE <= drive.free) {
            plan.expired.clear();
        }
        log.bytes_free = drive.free + plan.expired.iter().flat_map(|b| &b.1).map(|f| f.meta.size).sum::<u64>();
        if log.bytes_needed > 0 && log.bytes_needed + RESERVE > log.bytes_free {
            return Ok(Outcome::Full);
        }

        let purged = self.execute(set, &plan, now, log)?;
        set.note_modes(&plan.scans, &purged);
        self.look_after(set, plan.same, now, log, drive.kind == DriveKind::Network)?;
        tidy(&set.temp_dir());
        set.flush();
        Ok(if !log.missing_folders.is_empty() || log.skipped > 0 {
            Outcome::Hint
        } else if log.new + log.changed + log.deleted + log.purged + log.repaired > 0 {
            Outcome::Ok
        } else {
            Outcome::NoChanges
        })
    }

    /// exFAT, NTFS and most network devices take `A.txt` and `a.txt` for the same file.
    fn ignores_case(set: &BackupSet) -> Result<bool, Fail> {
        let probe = set.temp_dir().join("~lb-case");
        std::fs::write(&probe, b"")?;
        let same = copy::exists(&set.temp_dir().join("~LB-CASE"));
        copy::try_delete(&probe);
        Ok(same)
    }

    fn plan(&self, set: &mut BackupSet, folders: &[FolderRef], drive: &DriveEntry, now: Time, log: &mut LogEntry) -> Result<Plan, Fail> {
        let fat = drive.is_fat();
        let fold = Self::ignores_case(set)?;
        let key = |rel: &str| if fold { rel.to_lowercase() } else { rel.to_string() };
        // The Windows version writes the same list with its own separators.
        let mark = |alias: &str, rel: &str| format!("{alias}/{rel}").to_lowercase();
        let (mut deletes, mut copies, mut same, mut scans) = (vec![], vec![], vec![], vec![]);
        let mut waiting: HashMap<String, String> = set.info.waiting.drain(..).map(|w| (w.replace('\\', "/").to_lowercase(), w)).collect();
        let restore_waiting = |set: &mut BackupSet, w: HashMap<String, String>| set.info.waiting = w.into_values().collect();

        for f in folders {
            let source = scan_source(f, self.pc, folders, self.cancel);
            if source.cancelled {
                restore_waiting(set, waiting);
                return Err(Fail::Cancelled);
            }
            // A folder that cannot be found is never treated as "everything deleted".
            if source.missing || source.unreadable.iter().any(|u| u.is_empty()) {
                log.missing_folders.push(f.alias.clone());
                continue;
            }
            for u in &source.unreadable {
                log.add(Op::Skipped, &f.alias, u, 0, SkipReason::Denied);
            }
            for u in &source.odd {
                log.add(Op::Skipped, &f.alias, u, 0, SkipReason::Name);
            }
            let stored = match set.stored(&f.alias, self.cancel) {
                Ok(s) => s,
                Err(e) => {
                    restore_waiting(set, waiting);
                    return Err(e);
                }
            };
            let stored: HashMap<String, (String, FileMeta)> = stored.into_iter().map(|(rel, m)| (key(&rel), (rel, m))).collect();
            let base = f.resolve(self.pc).unwrap_or_default();
            let mut seen = HashSet::new();
            let mut files: Vec<_> = source.files.iter().collect();
            files.sort_by(|a, b| a.0.cmp(b.0));
            for (rel, m) in files {
                waiting.remove(&mark(&f.alias, rel));
                let step = |op, rel: &str| Step { op, alias: f.alias.clone(), rel: rel.into(), size: m.size, mode: m.mode, base: base.clone() };
                if !seen.insert(key(rel)) {
                    // The drive has room for only one of the two.
                    log.add(Op::Skipped, &f.alias, rel, m.size, SkipReason::Name);
                    continue;
                }
                match stored.get(&key(rel)) {
                    Some((_, old)) if copy::same(m, old, fat) => {
                        log.unchanged += 1;
                        same.push(step(Op::Repaired, rel));
                    }
                    _ if fat && m.size > FAT32_LIMIT => log.add(Op::Skipped, &f.alias, rel, m.size, SkipReason::TooLarge),
                    known => copies.push(step(if known.is_some() { Op::Changed } else { Op::New }, rel)),
                }
            }
            for (k, (rel, m)) in &stored {
                if !seen.contains(k) && !source.is_uncertain(rel) && !waiting.contains_key(&mark(&f.alias, rel)) {
                    deletes.push(Step { op: Op::Deleted, alias: f.alias.clone(), rel: rel.clone(), size: m.size, mode: 0, base: PathBuf::new() });
                }
            }
            scans.push((f.alias.clone(), source));
        }
        restore_waiting(set, waiting);

        // Folders the user no longer wants: their copies are kept for 30 days like any deleted file.
        for alias in set.stored_aliases() {
            if folders.iter().any(|f| same_name(&f.alias, &alias)) {
                continue;
            }
            for (rel, m) in set.stored(&alias, self.cancel)? {
                deletes.push(Step { op: Op::Deleted, alias: alias.clone(), rel, size: m.size, mode: 0, base: PathBuf::new() });
            }
        }
        deletes.sort_by_key(|s| s.key());
        let expired = set.batches().into_iter().filter(|b| now - b.1 >= keep_deleted()).map(|(dir, at)| (dir.clone(), set.batch_files(&dir, at, self.cancel))).collect();
        deletes.append(&mut copies);
        Ok(Plan { steps: deletes, same, expired, scans })
    }

    fn execute(&self, set: &BackupSet, plan: &Plan, now: Time, log: &mut LogEntry) -> Result<Vec<(String, String)>, Fail> {
        let mut purged = vec![];
        for (dir, files) in &plan.expired {
            if cancelled(self.cancel) {
                return Err(Fail::Cancelled);
            }
            if !tidy(dir) {
                if !set.is_alive() {
                    return Err(Fail::Target(io::ErrorKind::NotFound.into()));
                }
                continue;
            }
            for f in files {
                log.add(Op::Purged, &f.alias, &f.rel, f.meta.size, SkipReason::None);
                purged.push((f.alias.clone(), f.rel.clone()));
            }
        }

        let total: f64 = plan.steps.iter().map(Step::weight).sum();
        let mut done = 0.0;
        let mut watch = Instant::now();
        for (i, s) in plan.steps.iter().enumerate() {
            if cancelled(self.cancel) {
                return Err(Fail::Cancelled);
            }
            mine(set, &mut watch)?;
            let report = |extra: f64| {
                (self.report)(RunProgress { comparing: false, op: s.op, file: file_name(&s.rel), done: i + 1, total: plan.steps.len(), fraction: ((done + extra) / total).min(1.0), checking: false })
            };
            report(0.0);
            let result = if s.op == Op::Deleted {
                set.set_aside(&s.alias, &s.rel, now, false).map_err(Fail::Target).map(|_| {
                    BackupSet::remove_empty(set.file_path(&s.alias, &s.rel).parent(), &set.files_dir());
                    log.add(Op::Deleted, &s.alias, &s.rel, s.size, SkipReason::None);
                })
            } else {
                self.copy(set, s, now, log, &report)
            };
            match result {
                // The drive is fine, just this one file is not (for example a name the drive cannot store).
                Err(Fail::Target(e)) if !Fail::Target(io::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0))).disk_full() && set.is_alive() => {
                    let reason = if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENAMETOOLONG | libc::EILSEQ)) { SkipReason::Name } else { SkipReason::Error };
                    log.add(Op::Skipped, &s.alias, &s.rel, s.size, reason);
                }
                r => r?,
            }
            done += s.weight();
        }
        Ok(purged)
    }

    fn copy(&self, set: &BackupSet, s: &Step, now: Time, log: &mut LogEntry, report: &dyn Fn(f64)) -> Result<(), Fail> {
        let temp = set.temp_dir().join(format!("{}{}", copy::TEMP_PREFIX, Uuid::new_v4().simple()));
        let source = s.source();
        let mut result = CopyResult::Changed;
        // Programs save in several steps; a moment later the file is usually quiet.
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            let mut copied = 0.0;
            // Reading and writing stays possible for the owner, or the next run could not work with it.
            result = copy::to_temp(&source, &temp, Some(s.mode | 0o600), self.cancel, &mut |n| {
                copied += n as f64;
                report(copied)
            })?;
            if !matches!(result, CopyResult::Changed | CopyResult::Damaged) {
                break;
            }
        }
        if result != CopyResult::Ok {
            if result == CopyResult::SourceError && !copy::exists(&source) {
                // The drive or connection with the originals is gone, so this folder is not up to date.
                if !s.base.is_dir() && !log.missing_folders.contains(&s.alias) {
                    log.missing_folders.push(s.alias.clone());
                }
                // Otherwise deleted between comparing and copying: nothing to report, the next run sorts it out.
                return Ok(());
            }
            let reason = match result {
                CopyResult::Changed => SkipReason::ChangedWhileReading,
                CopyResult::Damaged => SkipReason::Damaged,
                CopyResult::Denied => SkipReason::Denied,
                _ => SkipReason::Error,
            };
            log.add(Op::Skipped, &s.alias, &s.rel, s.size, reason);
            return Ok(());
        }
        let last = set.file_path(&s.alias, &s.rel);
        let mut aside = None;
        let mut place = || -> io::Result<()> {
            copy::make_dirs(&set.files_dir(), last.parent().unwrap())?;
            if copy::exists(&last) {
                aside = Some(set.set_aside(&s.alias, &s.rel, now, true)?);
            }
            copy::move_new(&temp, &last)
        };
        if let Err(e) = place() {
            copy::try_delete(&temp);
            if let Some(a) = aside {
                let _ = copy::move_new(&a, &last);
            }
            return Err(e.into());
        }
        log.add(s.op, &s.alias, &s.rel, s.size, SkipReason::None);
        Ok(())
    }

    /// Compares some of the older copies with their originals, a few every day, until it starts over.
    /// Drives can lose data without a word; as long as the original is there, the copy can be made anew.
    fn look_after(&mut self, set: &BackupSet, mut same: Vec<Step>, now: Time, log: &mut LogEntry, far: bool) -> Result<(), Fail> {
        if self.check.is_zero() || same.is_empty() {
            return Ok(());
        }
        same.sort_by_key(|s| s.key());
        let first = same.iter().position(|s| s.key() > self.checked_to).unwrap_or(0);
        let time = Instant::now();
        let mut watch = Instant::now();
        (self.report)(progress(false, true));
        for i in 0..same.len() {
            if time.elapsed() >= self.check {
                break;
            }
            let s = &same[(first + i) % same.len()];
            mine(set, &mut watch)?;
            // One huge file should not turn a few minutes into hours.
            if s.size as f64 <= self.check.as_secs_f64() * (200u64 << 20) as f64 {
                match self.matches(set, s, far).and_then(|ok| if ok { Ok(()) } else { self.repair(set, s, now, log) }) {
                    // Everything is backed up already, so stopping here does no harm.
                    Err(Fail::Cancelled) => return Ok(()),
                    r => r?,
                }
            }
            self.checked_to = s.key();
        }
        Ok(())
    }

    fn repair(&self, set: &BackupSet, s: &Step, now: Time, log: &mut LogEntry) -> Result<(), Fail> {
        let (repaired, skipped) = (log.repaired, log.skipped);
        match self.copy(set, s, now, log, &|_| {}) {
            Err(Fail::Target(_)) if set.is_alive() => {}
            r => r?,
        }
        if log.repaired > repaired {
            return Ok(());
        }
        if log.skipped == skipped {
            log.add(Op::Skipped, &s.alias, &s.rel, s.size, SkipReason::Damaged);
        }
        copy::outdate(&set.file_path(&s.alias, &s.rel));
        Ok(())
    }

    fn matches(&self, set: &BackupSet, s: &Step, far: bool) -> Result<bool, Fail> {
        let source = s.source();
        let look = || std::fs::symlink_metadata(&source).ok().filter(|m| m.is_file()).map(|m| FileMeta::of(&m));
        let Some(before) = look() else { return Ok(true) };
        let original = match copy::hash_of(&source, false, self.cancel, &mut |_| {}) {
            Ok(h) => h,
            Err(Fail::Target(_)) => return Ok(true),
            Err(e) => return Err(e),
        };
        // Being worked on right now: the next run takes care of it.
        if look() != Some(before) || before.size != s.size {
            return Ok(true);
        }
        match copy::hash_of(&set.file_path(&s.alias, &s.rel), true, self.cancel, &mut |_| {}) {
            Ok(h) => Ok(h == original),
            Err(Fail::Target(e)) => {
                if !set.is_alive() {
                    return Err(Fail::Target(e));
                }
                // Read error, damaged file system: these copies are lost. Anything else says nothing about the content.
                // In the network the same number stands for all kinds of trouble with the connection.
                Ok(far || !matches!(e.raw_os_error(), Some(libc::EIO | libc::EUCLEAN | libc::EBADMSG)))
            }
            Err(e) => Err(e),
        }
    }
}

/// A run may take hours. If another PC takes the backup over meanwhile, this one stops.
fn mine(set: &BackupSet, watch: &mut Instant) -> Result<(), Fail> {
    if watch.elapsed() < Duration::from_secs(20) {
        return Ok(());
    }
    if set.is_taken_from(set.info.owner) {
        return Err(Fail::TakenOver);
    }
    *watch = Instant::now();
    Ok(())
}
