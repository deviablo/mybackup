use crate::models::{known, FolderRef, NetPlace};
use crate::scan::{self, ScanResult};
use crate::{linux, Cancel};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DriveKind { Internal, External, UsbStick, Network }

/// Whether this user may write to a drive. A freshly formatted ext4 drive belongs to root, for example.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access { Ok, ReadOnly, Denied }

#[derive(Clone, Debug, PartialEq)]
pub struct DriveEntry {
    /// Where it is mounted, for example `/media/anna/Backup`.
    pub root: PathBuf,
    /// Stays the same when the drive is mounted elsewhere: `uuid:…`, or the address of a place in the network.
    pub id: String,
    pub label: String,
    pub kind: DriveKind,
    /// File system as the kernel calls it, for example `ext4` or `vfat`.
    pub format: String,
    pub size: u64,
    pub free: u64,
    /// Names of the physical disks behind it. Empty if unknown.
    pub disks: Vec<String>,
    pub access: Access,
}

impl DriveEntry {
    /// FAT stores no files above 4 GB and local time.
    pub fn is_fat(&self) -> bool {
        matches!(self.format.as_str(), "vfat" | "msdos" | "fat")
    }

    /// True for the file systems of Linux, which take any name and keep file permissions.
    pub fn is_native(&self) -> bool {
        self.kind != DriveKind::Network && matches!(self.format.as_str(), "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs" | "zfs" | "bcachefs" | "tmpfs" | "jfs" | "reiserfs")
    }
}

/// Everything the service needs from the PC. Replaced in the demo and in tests. Called from worker threads.
pub trait Pc: Send + Sync {
    fn name(&self) -> String;
    fn home(&self) -> PathBuf;
    fn known_path(&self, kind: &str) -> PathBuf;
    fn drives(&self) -> Vec<DriveEntry>;
    /// True if a drive is connected that has to be formatted first.
    fn has_unformatted(&self) -> bool;
    /// A folder in the network, or None if it cannot be reached right now.
    fn share(&self, place: &NetPlace) -> Option<DriveEntry>;
    /// Physical disks of a path, empty if unknown.
    fn disks_of(&self, path: &Path) -> Vec<String>;
    /// Tries to mount a drive that is connected but not mounted, by [`DriveEntry::id`].
    fn mount(&self, _id: &str) -> bool {
        false
    }
}

impl FolderRef {
    pub fn resolve(&self, pc: &dyn Pc) -> Option<PathBuf> {
        match (&self.known, &self.path) {
            (Some(k), _) => Some(pc.known_path(k)),
            (None, Some(p)) if !p.is_empty() => Some(PathBuf::from(p)),
            _ => None,
        }
    }

    pub fn is_rest(&self) -> bool {
        self.known.as_deref() == Some(known::REST)
    }
}

/// Data of programs, as `AppData` is on Windows, and what tools download again by themselves.
const NOT_IN_REST: [&str; 14] =
    [".cache", ".config", ".local", ".var", "snap", ".nuget", ".gradle", ".m2", ".npm", ".cargo", ".rustup", ".Trash", ".dbus", ".gvfs"];

/// Reads the originals of a folder. For "everything else" that is the home folder without program data,
/// caches of developer tools and all folders that have an entry of their own.
pub fn scan_source(f: &FolderRef, pc: &dyn Pc, folders: &[FolderRef], cancel: &Cancel) -> ScanResult {
    let Some(root) = f.resolve(pc) else { return ScanResult { missing: true, ..Default::default() } };
    if !f.is_rest() {
        return scan::scan(&root, cancel, &|_| false);
    }
    let mut skip: HashSet<String> = NOT_IN_REST.iter().map(|s| s.to_string()).collect();
    // Also when switched off: whoever deselects "Videos" does not want to find them here.
    let own = folders.iter().filter(|x| x.active && x.known.is_none()).filter_map(|x| x.path.as_ref()).map(PathBuf::from);
    for p in known::ALL.iter().filter(|k| **k != known::REST).map(|k| pc.known_path(k)).chain(own) {
        if let Ok(rel) = normalize(&p).strip_prefix(normalize(&root)) {
            if !rel.as_os_str().is_empty() {
                skip.insert(rel.to_string_lossy().into_owned());
            }
        }
    }
    scan::scan(&root, cancel, &|rel| skip.contains(rel))
}

/// True if "everything else" covers this path.
pub fn rest_covers(path: &Path, home: &Path) -> bool {
    match normalize(path).strip_prefix(normalize(home)) {
        Ok(rel) => match rel.components().next() {
            Some(first) => !NOT_IN_REST.iter().any(|n| first.as_os_str() == *n) && !linux::mount_between(home, path),
            None => false,
        },
        Err(_) => false,
    }
}

/// Removes `.`, `..` and trailing slashes without looking at the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The real place behind links, as far as the path exists.
pub fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| normalize(path))
}

/// True if `path` is `folder` or lies below it.
pub fn is_inside(path: &Path, folder: &Path) -> bool {
    normalize(path).starts_with(normalize(folder))
}
