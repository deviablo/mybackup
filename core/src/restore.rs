use crate::copy::{self, CopyResult, Fail};
use crate::engine::{Report, PER_FILE};
use crate::models::*;
use crate::scan::FileMeta;
use crate::set::{numbered, BackupSet, DeletedFile, Modes};
use crate::words::t;
use crate::{cancelled, Cancel};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// KeepNewer is for a new PC: files there stay, but if the backup has a newer version, it is put next to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictMode { KeepBoth, Replace, KeepExisting, KeepNewer }

#[derive(Clone, Debug)]
pub struct RestoreItem {
    pub alias: String,
    pub rel: String,
    /// File inside the backup
    pub source: PathBuf,
    /// Where it belongs on this PC
    pub target: PathBuf,
    pub meta: FileMeta,
    /// Set for files from the "deleted and older versions" area
    pub deleted: Option<DeletedFile>,
}

#[derive(Clone, Debug, Default)]
pub struct RestoreResult {
    pub restored: usize,
    pub identical: usize,
    pub kept: usize,
    pub disk_full: bool,
    pub cancelled: bool,
    pub backup_lost: bool,
    pub items: Vec<(String, String, u64)>,
    pub failed: Vec<String>,
}

impl RestoreResult {
    pub fn complete(&self) -> bool {
        self.failed.is_empty() && !self.disk_full && !self.cancelled && !self.backup_lost
    }
}

pub fn conflicts(i: &RestoreItem) -> bool {
    copy::exists(&i.target) && !same_as(i, &i.target)
}

fn same_as(i: &RestoreItem, path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == i.meta.size && copy::near(FileMeta::of(&m).modified, i.meta.modified))
}

pub fn restore(set: &BackupSet, items: &[RestoreItem], mode: ConflictMode, report: Report, cancel: &Cancel) -> RestoreResult {
    let mut r = RestoreResult::default();
    let modes = set.modes();
    let total: f64 = items.iter().map(|i| i.meta.size as f64 + PER_FILE).sum();
    let mut done = 0.0;
    for (n, i) in items.iter().enumerate() {
        if cancelled(cancel) {
            r.cancelled = true;
            break;
        }
        let tell = |extra: f64| {
            let file = i.rel.rsplit('/').next().unwrap_or_default().to_string();
            report(RunProgress { comparing: false, op: Op::Recovered, file, done: n + 1, total: items.len(), fraction: ((done + extra) / total).min(1.0), checking: false })
        };
        tell(0.0);
        match one(i, mode, &modes, &mut r, &tell, cancel) {
            Ok(()) => {}
            Err(Fail::Cancelled) => {
                r.cancelled = true;
                break;
            }
            Err(e) if e.disk_full() => {
                r.disk_full = true;
                break;
            }
            Err(_) => r.failed.push(i.target.display().to_string()),
        }
        if !r.failed.is_empty() && !set.is_alive() {
            r.backup_lost = true;
            break;
        }
        done += i.meta.size as f64 + PER_FILE;
    }
    r
}

fn one(i: &RestoreItem, mode: ConflictMode, modes: &Modes, r: &mut RestoreResult, tell: &dyn Fn(f64), cancel: &Cancel) -> Result<(), Fail> {
    let mut target = i.target.clone();
    if copy::exists(&target) {
        if same_as(i, &target) {
            r.identical += 1;
            return Ok(());
        }
        match mode {
            ConflictMode::KeepExisting => {
                r.kept += 1;
                return Ok(());
            }
            ConflictMode::KeepNewer => {
                if fs::metadata(&target).is_ok_and(|m| i.meta.modified <= FileMeta::of(&m).modified) {
                    r.kept += 1;
                    return Ok(());
                }
                // Already done before an interruption.
                if same_as(i, &named(&target, 1)) {
                    r.identical += 1;
                    return Ok(());
                }
                target = free_name(&target);
            }
            ConflictMode::KeepBoth => target = free_name(&target),
            ConflictMode::Replace => {}
        }
    }
    let dir = target.parent().unwrap().to_path_buf();
    make_folders(i, &dir, modes)?;
    let temp = dir.join(format!("{}{}", copy::TEMP_PREFIX, Uuid::new_v4().simple()));
    let bits = modes.get(&format!("{}/{}", i.alias, i.rel)).and_then(|m| u32::from_str_radix(m, 8).ok()).map(|m| m & 0o777);
    let mut result = CopyResult::Damaged;
    for _ in 0..3 {
        let mut copied = 0.0;
        result = copy::to_temp(&i.source, &temp, bits, cancel, &mut |n| {
            copied += n as f64;
            tell(copied)
        })?;
        if result != CopyResult::Damaged {
            break;
        }
    }
    if result != CopyResult::Ok {
        r.failed.push(i.target.display().to_string());
        return Ok(());
    }
    let moved = if mode == ConflictMode::Replace {
        // If the original is a link, the file behind it is meant.
        fs::rename(&temp, fs::canonicalize(&target).unwrap_or(target))
    } else {
        copy::move_new(&temp, &target)
    };
    if let Err(e) = moved {
        copy::try_delete(&temp);
        return Err(e.into());
    }
    r.restored += 1;
    r.items.push((i.alias.clone(), i.rel.clone(), i.meta.size));
    if let Some(d) = &i.deleted {
        copy::try_delete(&d.full_path);
    }
    Ok(())
}

/// Creates the folders of a file, those with special permissions (such as `.ssh`) the way they were.
fn make_folders(i: &RestoreItem, dir: &Path, modes: &Modes) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let missing: Vec<PathBuf> = dir.ancestors().take_while(|a| !copy::exists(a)).map(Path::to_path_buf).collect();
    fs::create_dir_all(dir)?;
    let depth = i.rel.split('/').count() - 1;
    let parts: Vec<&str> = i.rel.split('/').collect();
    for (up, path) in missing.iter().enumerate().take(depth) {
        let key = format!("{}/{}/", i.alias, parts[..depth - up].join("/"));
        if let Some(m) = modes.get(&key).and_then(|m| u32::from_str_radix(m, 8).ok()) {
            // Without the right to write, the files could not follow.
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(m & 0o777 | 0o700));
        }
    }
    Ok(())
}

fn free_name(path: &Path) -> PathBuf {
    (1..).map(|i| named(path, i)).find(|p| !copy::exists(p)).unwrap()
}

fn named(path: &Path, i: usize) -> PathBuf {
    let word = t("restored");
    numbered(path, &if i > 1 { format!("({word} {i})") } else { format!("({word})") })
}
