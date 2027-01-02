use crate::{cancelled, copy, linux, Cancel};
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileMeta {
    pub size: u64,
    /// Milliseconds since 1970, may be negative.
    pub modified: i64,
    pub mode: u32,
}

impl FileMeta {
    pub fn of(m: &fs::Metadata) -> Self {
        Self { size: m.len(), modified: m.mtime().saturating_mul(1000).saturating_add(m.mtime_nsec() / 1_000_000), mode: m.mode() & 0o777 }
    }
}

/// Contents of a folder tree. Paths are relative to the root and separated by `/`.
#[derive(Default, Debug)]
pub struct ScanResult {
    pub files: HashMap<String, FileMeta>,
    pub dirs: HashMap<String, u32>,
    /// Folders that could not be read. Nothing below them may be treated as deleted.
    pub unreadable: Vec<String>,
    /// Other drives mounted in here. They are left out, but what lies below is unknown, not deleted.
    pub mounts: Vec<String>,
    /// Names that are no valid text. They cannot be described in the backup.
    pub odd: Vec<String>,
    pub missing: bool,
    pub cancelled: bool,
}

impl ScanResult {
    pub fn is_uncertain(&self, rel: &str) -> bool {
        self.unreadable.iter().chain(&self.mounts).any(|u| u.is_empty() || rel.strip_prefix(u.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('/')))
    }
    pub fn size(&self) -> u64 {
        self.files.values().map(|f| f.size).sum()
    }
}

/// Files that programs leave behind while working.
fn is_ignored(name: &str) -> bool {
    name.eq_ignore_ascii_case("desktop.ini") || name.eq_ignore_ascii_case("thumbs.db") || name.starts_with("~$") || name.starts_with(copy::TEMP_PREFIX)
        || name.starts_with(".~lock.") && name.ends_with('#') || name.starts_with(".goutputstream-") || name.starts_with(".fuse_hidden") || name.starts_with(".nfs0")
}

/// Folders that network storage or file systems add by themselves: previews, recycle bins and the like.
pub fn is_foreign_folder(name: &str) -> bool {
    matches!(name, "@eaDir" | ".@__thumb" | "#recycle" | "@Recycle" | ".recycle" | "lost+found") || name.starts_with(".Trash-")
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// `skip` decides by relative path what to leave out, including everything below it.
pub fn scan(root: &Path, cancel: &Cancel, skip: &dyn Fn(&str) -> bool) -> ScanResult {
    let mut result = ScanResult::default();
    if !root.is_dir() {
        result.missing = true;
        return result;
    }
    let mounts = linux::mount_points();
    let base = crate::paths::real(root);
    let mut todo: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = todo.pop() {
        if cancelled(cancel) {
            result.cancelled = true;
            return result;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => {
                result.unreadable.push(rel);
                continue;
            }
        };
        for e in entries {
            // Half a listing is as bad as none.
            let Ok(e) = e else {
                result.unreadable.push(rel.clone());
                break;
            };
            let name = e.file_name();
            let Some(name) = name.to_str() else {
                result.odd.push(join(&rel, &name.to_string_lossy()));
                continue;
            };
            let path = join(&rel, name);
            // This does not follow links: they lead elsewhere and could loop or copy foreign data.
            let meta = match e.metadata() {
                Ok(m) => m,
                Err(x) if x.kind() == ErrorKind::NotFound => continue,
                Err(_) => {
                    result.unreadable.push(path);
                    continue;
                }
            };
            if meta.is_dir() {
                if is_foreign_folder(name) || skip(&path) {
                    continue;
                }
                if !mounts.is_empty() && mounts.contains(&base.join(&path)) {
                    result.mounts.push(path);
                    continue;
                }
                result.dirs.insert(path.clone(), meta.mode() & 0o777);
                todo.push((e.path(), path));
            } else if meta.is_file() && !is_ignored(name) && !skip(&path) {
                // Pipes, sockets and devices have no content to save.
                result.files.insert(path, FileMeta::of(&meta));
            }
        }
    }
    result
}
