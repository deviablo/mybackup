use crate::words::t;
use chrono::{DateTime, FixedOffset};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub type Time = DateTime<FixedOffset>;

/// Kinds of folders every desktop knows. The names are those of the Windows version, so backups can move between both.
pub mod known {
    use super::t;
    pub const DESKTOP: &str = "Desktop";
    pub const DOCUMENTS: &str = "Documents";
    pub const PICTURES: &str = "Pictures";
    pub const VIDEOS: &str = "Videos";
    pub const MUSIC: &str = "Music";
    /// Everything else in the home folder. See [`crate::paths::scan_source`] for what is left out.
    pub const REST: &str = "UserProfile";
    pub const ALL: [&str; 6] = [DESKTOP, DOCUMENTS, PICTURES, VIDEOS, MUSIC, REST];

    pub fn default_alias(kind: &str) -> String {
        match kind {
            DESKTOP => t("Desktop"),
            DOCUMENTS => t("Documents"),
            PICTURES => t("Pictures"),
            VIDEOS => t("Videos"),
            MUSIC => t("Music"),
            REST => t("Everything else"),
            _ => kind.to_string(),
        }
    }
}

/// A folder the user wants to protect. Known folders are stored by kind, so they survive a move or a new user name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FolderRef {
    /// Name of the folder inside the backup. Unique, never contains separators.
    pub alias: String,
    /// One of [`known::ALL`], or None for a folder the user picked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub known: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// False once the user removed the folder; kept so deleted files can still find their way home.
    pub active: bool,
}

/// The self description stored next to the files (backup.json). Everything needed to recover on a new PC.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BackupInfo {
    pub version: i32,
    pub id: Uuid,
    pub pc: String,
    /// Language of the folder names inside the backup, "de" or "en". Fixed once the backup exists.
    /// Descriptions that do not say it are German, so this default must never change.
    pub names: String,
    pub user_profile: String,
    pub hour: u32,
    /// Only backed up when the user asks for it.
    pub manual: bool,
    /// The installation that writes here. If another PC took the backup over, this one must keep its hands off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<Uuid>,
    /// Files (`folder\path`) that could not be brought back to a new PC. They are missing there, but nobody deleted them.
    pub waiting: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_completed: Option<Time>,
    pub folders: Vec<FolderRef>,
    /// Names are stored as described in [`crate::names`]. Fixed once the backup exists.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub encoded: bool,
    /// What only the Windows version knows, such as its list of programs. Kept as it is.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Default for BackupInfo {
    fn default() -> Self {
        Self {
            version: 1, id: Uuid::nil(), pc: String::new(), names: "de".into(), user_profile: String::new(), hour: 20, manual: false,
            owner: None, waiting: vec![], last_completed: None, folders: vec![], encoded: false, other: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState { #[default] None, Ok, Hint, Interrupted, Cancelled, Full, Error }

/// A folder on another device in the network. `root` is its address, for example `smb://nas/Backup`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct NetPlace {
    pub root: String,
    pub name: String,
    pub host: String,
}

/// Local settings of this installation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppConfig {
    pub setup_done: bool,
    /// Identifies this installation, see [`BackupInfo::owner`].
    pub install: Uuid,
    pub hour: u32,
    /// No daily backup, the user starts every one.
    pub manual: bool,
    /// The user was already told that the last backup is a while ago.
    pub reminded: bool,
    pub network: Vec<NetPlace>,
    pub folders: Vec<FolderRef>,
    pub backup_id: Option<Uuid>,
    /// Every backup this installation ever wrote to. Others belong to another PC or an earlier installation.
    pub own_ids: Vec<Uuid>,
    pub drive_name: String,
    /// Tells drives apart, whatever they are called. See [`crate::DriveEntry::id`].
    pub drive_id: String,
    /// How far the check of older copies got, by `backup id|alias/file`.
    pub checked: String,
    pub next_due: Option<Time>,
    pub pending: bool,
    /// True while files are being copied. Still true at start-up means the last run did not finish.
    pub run_active: bool,
    pub recovering: bool,
    pub last_state: RunState,
    /// The first few of them, for the overview.
    pub skipped_files: Vec<String>,
    pub skipped_count: usize,
    pub missing_folders: Vec<String>,
    /// When each folder was last saved, by `backup id|alias`.
    pub saved: HashMap<String, Time>,
    pub background_hint_shown: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            setup_done: false, install: Uuid::new_v4(), hour: 20, manual: false, reminded: false, network: vec![], folders: vec![], backup_id: None, own_ids: vec![],
            drive_name: String::new(), drive_id: String::new(), checked: String::new(), next_due: None, pending: false, run_active: false, recovering: false,
            last_state: RunState::None, skipped_files: vec![], skipped_count: 0, missing_folders: vec![], saved: HashMap::new(), background_hint_shown: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op { New, Changed, Deleted, Purged, Skipped, Recovered, Repaired }

/// Name: the drive cannot store a file of this name, or the name is not readable text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkipReason { #[default] None, ChangedWhileReading, TooLarge, Error, Damaged, Denied, Name }

/// Missing: the drive was not connected. Gone: the drive was there, but not the backup on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome { #[default] Ok, NoChanges, Hint, Interrupted, Cancelled, Full, Missing, Gone, Error, Recovered }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger { First, Scheduled, CaughtUp, #[default] Manual, Resumed, Setup }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LogItem {
    pub op: Op,
    pub folder: String,
    pub file: String,
    pub size: u64,
    #[serde(default)]
    pub reason: SkipReason,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LogEntry {
    pub id: Uuid,
    pub from: Time,
    pub at: Time,
    pub runs: u32,
    pub drive: String,
    /// The drive is a device in the network.
    pub far: bool,
    pub trigger: Trigger,
    pub outcome: Outcome,
    pub new: usize,
    pub changed: usize,
    pub deleted: usize,
    pub purged: usize,
    pub skipped: usize,
    pub recovered: usize,
    /// Copies that no longer matched their original and were replaced.
    pub repaired: usize,
    pub unchanged: usize,
    pub bytes_needed: u64,
    pub bytes_free: u64,
    pub error: Option<String>,
    pub missing_folders: Vec<String>,
    pub items: Vec<LogItem>,
}

impl LogEntry {
    /// Only this many files are listed per run; the counters are always exact.
    pub const MAX_ITEMS: usize = 2000;

    pub fn at(now: Time) -> Self {
        Self { id: Uuid::new_v4(), from: now, at: now, runs: 1, ..Default::default() }
    }

    pub fn add(&mut self, op: Op, folder: &str, file: &str, size: u64, reason: SkipReason) {
        match op {
            Op::New => self.new += 1,
            Op::Changed => self.changed += 1,
            Op::Deleted => self.deleted += 1,
            Op::Purged => self.purged += 1,
            Op::Skipped => self.skipped += 1,
            Op::Recovered => self.recovered += 1,
            Op::Repaired => self.repaired += 1,
        }
        // Whatever needs attention is always listed, no matter how much else happened.
        if self.items.len() < Self::MAX_ITEMS || op == Op::Skipped && self.items.len() < Self::MAX_ITEMS + 500 {
            self.items.push(LogItem { op, folder: folder.into(), file: file.into(), size, reason });
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunProgress {
    pub comparing: bool,
    pub op: Op,
    pub file: String,
    pub done: usize,
    pub total: usize,
    pub fraction: f64,
    pub checking: bool,
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(end);
    s.into()
}

/// Writes JSON so that a power cut leaves either the old or the new file, never half of one.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let text = serde_json::to_vec_pretty(value)?;
    let tmp = beside(path, ".tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(&text)?;
    f.sync_all()?;
    drop(f);
    if let Ok(old) = fs::read(path) {
        // Not with fs::copy: it insists on permissions, which places in the network do not have.
        fs::write(beside(path, ".bak"), old)?;
    }
    fs::rename(&tmp, path)?;
    // The new name itself has to reach the disk too. Not every file system offers that.
    if let Some(dir) = path.parent() {
        let _ = File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    [path.to_path_buf(), beside(path, ".bak")].iter().find_map(|p| serde_json::from_slice(&fs::read(p).ok()?).ok())
}
