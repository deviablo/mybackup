use crate::copy::{self, Fail};
use crate::models::{read_json, write_json, BackupInfo, Time};
use crate::paths::DriveEntry;
use crate::scan::{self, FileMeta, ScanResult};
use crate::{names, words, Cancel};
use chrono::{Duration, Local, NaiveDateTime, TimeZone};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// A file that was deleted or replaced in the original and is kept for a while.
#[derive(Clone, Debug)]
pub struct DeletedFile {
    pub alias: String,
    pub rel: String,
    pub full_path: PathBuf,
    pub meta: FileMeta,
    pub since: Time,
    pub old_version: bool,
}

/// One backup on a drive. Plain files, readable without this app:
/// ```text
/// /media/anna/Backup drive/Backup/my-pc/backup.json        what this is and where it came from
/// …/permissions.json                                       file permissions that differ from the usual ones
/// …/Files/Pictures/…                                       current state
/// …/Deleted/{time}/deleted|version/Pictures/…
/// ```
/// Backups created in German use `Dateien` and `Geloescht/{time}/geloescht|version` instead, see [`BackupInfo::names`].
#[derive(Clone, Debug)]
pub struct BackupSet {
    pub root: PathBuf,
    pub drive_root: PathBuf,
    pub info: BackupInfo,
}

pub const CONTAINER: &str = "Backup";
pub const INFO_NAME: &str = "backup.json";
const MODES_NAME: &str = "permissions.json";
const STAMP: &str = "%Y-%m-%d_%H-%M-%S";

/// Permissions by `folder/path`, folders end with `/`. Only those that are not usual.
pub type Modes = BTreeMap<String, String>;

pub fn keep_deleted() -> Duration {
    Duration::days(30)
}

/// Characters that no system allows in a folder name.
fn is_bad(c: char) -> bool {
    c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// Makes a name for a folder in the backup that every system can store.
pub fn clean_name(name: &str, otherwise: &str) -> String {
    let n: String = name.chars().map(|c| if is_bad(c) { '_' } else { c }).collect();
    let n = n.trim_matches([' ', '.']);
    if n.is_empty() { otherwise.into() } else { n.into() }
}

/// The description comes from a drive and may be damaged or manipulated, so names must not lead out of the backup.
pub fn is_valid_alias(a: &str) -> bool {
    !a.is_empty() && a != "." && a != ".." && !a.contains(is_bad)
}

pub fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

impl BackupSet {
    fn german(&self) -> bool {
        self.info.names == "de"
    }
    pub fn files_dir(&self) -> PathBuf {
        self.root.join(if self.german() { "Dateien" } else { "Files" })
    }
    pub fn deleted_dir(&self) -> PathBuf {
        self.root.join(if self.german() { "Geloescht" } else { "Deleted" })
    }
    pub fn temp_dir(&self) -> PathBuf {
        self.root.join(".tmp")
    }
    fn info_path(&self) -> PathBuf {
        self.root.join(INFO_NAME)
    }
    fn deleted_kind(&self, old_version: bool) -> &'static str {
        if old_version { "version" } else if self.german() { "geloescht" } else { "deleted" }
    }

    pub fn is_alive(&self) -> bool {
        self.info_path().is_file()
    }

    pub fn has_files(&self) -> bool {
        fn any(dir: &Path) -> bool {
            let Ok(entries) = fs::read_dir(dir) else { return false };
            let mut dirs = vec![];
            for e in entries.flatten() {
                match e.file_type() {
                    Ok(t) if t.is_file() => return true,
                    Ok(t) if t.is_dir() => dirs.push(e.path()),
                    _ => {}
                }
            }
            dirs.iter().any(|d| any(d))
        }
        self.is_alive() && any(&self.files_dir())
    }

    pub fn find_all(drives: &[DriveEntry]) -> Vec<BackupSet> {
        let mut list = vec![];
        for drive in drives {
            let Ok(entries) = fs::read_dir(drive.root.join(CONTAINER)) else { continue };
            for root in entries.flatten().map(|e| e.path()) {
                if let Some(info) = read_json::<BackupInfo>(&root.join(INFO_NAME)) {
                    if info.version == 1 && !info.id.is_nil() && info.folders.iter().all(|f| is_valid_alias(&f.alias)) {
                        list.push(BackupSet { root, drive_root: drive.root.clone(), info });
                    }
                }
            }
        }
        list
    }

    pub fn create(drive: &DriveEntry, mut info: BackupInfo) -> io::Result<BackupSet> {
        info.id = Uuid::new_v4();
        info.names = if words::german() { "de" } else { "en" }.into();
        info.encoded = !drive.is_native();
        let name = clean_name(&info.pc, "PC");
        let container = drive.root.join(CONTAINER);
        copy::make_dirs(&drive.root, &container)?;
        let mut root = container.join(&name);
        let mut i = 2;
        while copy::exists(&root) {
            root = container.join(format!("{name}-{i}"));
            i += 1;
        }
        let set = BackupSet { root, drive_root: drive.root.clone(), info };
        fs::create_dir(&set.root)?;
        // Other users of this PC have no business in here.
        let _ = fs::set_permissions(&set.root, fs::Permissions::from_mode(0o700));
        fs::create_dir(set.files_dir())?;
        set.save_info()?;
        Ok(set)
    }

    /// True if another PC has taken the backup over in the meantime. Looks at the drive, not at what was read earlier.
    pub fn is_taken_from(&self, owner: Option<Uuid>) -> bool {
        owner.is_some() && read_json::<BackupInfo>(&self.info_path()).and_then(|i| i.owner).is_some_and(|now| Some(now) != owner)
    }

    pub fn save_info(&self) -> io::Result<()> {
        write_json(&self.info_path(), &self.info)
    }

    pub fn is_part_of_backup(dir: &Path) -> bool {
        dir.join(INFO_NAME).is_file() || dir.parent().is_some_and(|p| p.join(INFO_NAME).is_file())
    }

    fn encode(&self, rel: &str) -> String {
        if self.info.encoded { names::encode(rel).into_owned() } else { rel.into() }
    }

    pub fn file_path(&self, alias: &str, rel: &str) -> PathBuf {
        self.files_dir().join(alias).join(self.encode(rel))
    }

    /// Reads a folder of the backup and turns the names back into the original ones.
    pub fn read(&self, dir: &Path, cancel: &Cancel) -> ScanResult {
        let mut r = scan::scan(dir, cancel, &|_| false);
        if self.info.encoded {
            r.files = r.files.into_iter().map(|(k, v)| (names::decode(&k).into_owned(), v)).collect();
        }
        r
    }

    pub fn stored_aliases(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.files_dir()) else { return vec![] };
        let mut all: Vec<String> = entries.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| !scan::is_foreign_folder(n)).collect();
        all.sort();
        all
    }

    /// Reads what is stored for a folder. An incomplete view would lead to wrong decisions, so any doubt is an error.
    pub fn stored(&self, alias: &str, cancel: &Cancel) -> Result<HashMap<String, FileMeta>, Fail> {
        let r = self.read(&self.files_dir().join(alias), cancel);
        if r.cancelled {
            return Err(Fail::Cancelled);
        }
        let bad = |what: &str| Fail::Target(io::Error::other(words::t("Cannot read “{0}” in the backup.").replace("{0}", what)));
        if let Some(u) = r.unreadable.first() {
            return Err(bad(&format!("{alias}/{u}")));
        }
        // "Not there" is also said when a connection drops; listing the folder above tells the two apart.
        if r.missing {
            for e in fs::read_dir(self.files_dir()).or_else(|e| if e.kind() == ErrorKind::NotFound && self.is_alive() { fs::read_dir(&self.root) } else { Err(e) })? {
                if e?.file_name() == *alias {
                    return Err(bad(alias));
                }
            }
        }
        if !self.is_alive() {
            return Err(Fail::Target(ErrorKind::NotFound.into()));
        }
        Ok(r.files)
    }

    // ---- Permissions

    pub fn modes(&self) -> Modes {
        read_json(&self.root.join(MODES_NAME)).unwrap_or_default()
    }

    /// Notes the permissions of the originals, because many drives cannot store them.
    /// Those of deleted files stay until the file is `purged`.
    pub fn note_modes(&self, scans: &[(String, ScanResult)], purged: &[(String, String)]) {
        let old = self.modes();
        let mut new = old.clone();
        for (alias, rel) in purged {
            new.remove(&format!("{alias}/{rel}"));
        }
        for (alias, s) in scans {
            let mut note = |key: String, mode: u32, usual: [u32; 2]| {
                if usual.contains(&mode) { new.remove(&key); } else { new.insert(key, format!("{mode:03o}")); }
            };
            for (rel, m) in &s.files {
                note(format!("{alias}/{rel}"), m.mode, [0o644, 0o664]);
            }
            for (rel, m) in &s.dirs {
                note(format!("{alias}/{rel}/"), *m, [0o755, 0o775]);
            }
        }
        if new != old {
            let _ = write_json(&self.root.join(MODES_NAME), &new);
        }
    }

    // ---- Deleted files

    pub fn stamp(at: Time) -> String {
        at.with_timezone(&Local).format(STAMP).to_string()
    }

    pub fn batches(&self) -> Vec<(PathBuf, Time)> {
        let Ok(entries) = fs::read_dir(self.deleted_dir()) else { return vec![] };
        entries
            .flatten()
            .filter_map(|e| {
                let t = NaiveDateTime::parse_from_str(e.file_name().to_str()?, STAMP).ok()?;
                Some((e.path(), Local.from_local_datetime(&t).earliest()?.fixed_offset()))
            })
            .collect()
    }

    pub fn deleted(&self, cancel: &Cancel) -> Vec<DeletedFile> {
        let mut list: Vec<_> = self.batches().iter().flat_map(|(dir, at)| self.batch_files(dir, *at, cancel)).collect();
        list.sort_by(|a, b| b.since.cmp(&a.since).then_with(|| a.rel.to_lowercase().cmp(&b.rel.to_lowercase())));
        list
    }

    pub fn batch_files(&self, dir: &Path, at: Time, cancel: &Cancel) -> Vec<DeletedFile> {
        let mut list = vec![];
        for old_version in [false, true] {
            let Ok(aliases) = fs::read_dir(dir.join(self.deleted_kind(old_version))) else { continue };
            for a in aliases.flatten() {
                let Ok(alias) = a.file_name().into_string() else { continue };
                for (rel, meta) in scan::scan(&a.path(), cancel, &|_| false).files {
                    let full_path = a.path().join(&rel);
                    let rel = if self.info.encoded { names::decode(&rel).into_owned() } else { rel };
                    list.push(DeletedFile { alias: alias.clone(), rel, full_path, meta, since: at, old_version });
                }
            }
        }
        list
    }

    /// Moves a stored file aside. Returns where it went, so the move can be undone.
    pub fn set_aside(&self, alias: &str, rel: &str, at: Time, old_version: bool) -> io::Result<PathBuf> {
        let wanted = self.deleted_dir().join(Self::stamp(at)).join(self.deleted_kind(old_version)).join(alias).join(self.encode(rel));
        copy::make_dirs(&self.root, wanted.parent().unwrap())?;
        let mut free = wanted.clone();
        let mut i = 2;
        loop {
            match copy::move_new(&self.file_path(alias, rel), &free) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => free = numbered(&wanted, &format!("({i})")),
                r => return r.map(|_| free),
            }
            i += 1;
        }
    }

    pub fn delete_tree(dir: &Path) -> io::Result<()> {
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Removes empty folders from `dir` upwards, but never `stop` itself.
    pub fn remove_empty(dir: Option<&Path>, stop: &Path) {
        let mut dir = dir;
        while let Some(d) = dir.filter(|d| d.starts_with(stop) && *d != stop) {
            // Fails if there is something in it, which is just what is needed.
            match fs::remove_dir(d) {
                Err(e) if e.kind() != ErrorKind::NotFound => return,
                _ => dir = d.parent(),
            }
        }
    }

    /// Waits until everything has reached the drive, so it can be unplugged.
    pub fn flush(&self) {
        if let Ok(d) = fs::File::open(&self.root) {
            let _ = rustix::fs::syncfs(&d);
        }
    }
}

/// `a.txt` becomes `a (2).txt`.
pub fn numbered(path: &Path, what: &str) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let end = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    path.with_file_name(format!("{stem} {what}{end}"))
}
