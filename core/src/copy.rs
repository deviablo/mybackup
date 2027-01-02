use crate::scan::FileMeta;
use crate::{cancelled, Cancel};
use rustix::fs::{Advice, RenameFlags, Timespec, Timestamps};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const TEMP_PREFIX: &str = "~lb-";
const SIZE: usize = 1 << 20;
const PAGE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyResult { Ok, Changed, SourceError, Denied, Damaged }

/// Why work on a file ended early.
#[derive(Debug)]
pub enum Fail {
    /// Problem on the receiving side, as opposed to an unreadable source file.
    Target(io::Error),
    Cancelled,
    TakenOver,
}

impl Fail {
    pub fn disk_full(&self) -> bool {
        matches!(self, Fail::Target(e) if matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)))
    }
}
impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Fail::Target(e) => f.write_str(&crate::words::error(e)),
            Fail::Cancelled => f.write_str(&crate::words::t("Stopped")),
            Fail::TakenOver => f.write_str(&crate::words::t("Another PC uses this backup now")),
        }
    }
}
impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        Fail::Target(e)
    }
}

type Hook = Arc<dyn Fn(&Path) + Send + Sync>;
/// Lets the tests damage a file after it was written, by folder.
#[doc(hidden)]
pub static BEFORE_CHECK: Mutex<Option<HashMap<PathBuf, Hook>>> = Mutex::new(None);

fn hook(temp: &Path) {
    let found = BEFORE_CHECK.lock().unwrap().as_ref().and_then(|m| m.iter().find(|(k, _)| temp.starts_with(k)).map(|(_, h)| h.clone()));
    if let Some(h) = found {
        h(temp);
    }
}

fn source_error(e: &io::Error) -> CopyResult {
    if e.kind() == ErrorKind::PermissionDenied { CopyResult::Denied } else { CopyResult::SourceError }
}

/// Copies into a temporary file, reads it back from the drive and compares.
/// The caller moves it into place, so no half written file is ever visible.
/// Without `mode` the file gets the usual permissions of a new file.
pub fn to_temp(source: &Path, temp: &Path, mode: Option<u32>, cancel: &Cancel, copied: &mut dyn FnMut(u64)) -> Result<CopyResult, Fail> {
    let result = copy_checked(source, temp, mode, cancel, copied);
    if !matches!(result, Ok(CopyResult::Ok)) {
        try_delete(temp);
    }
    result
}

fn copy_checked(source: &Path, temp: &Path, mode: Option<u32>, cancel: &Cancel, copied: &mut dyn FnMut(u64)) -> Result<CopyResult, Fail> {
    // Whatever it was during the comparison: a link is not followed, and a pipe must not block.
    let opened = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(source).and_then(|f| f.metadata().map(|m| (f, m)));
    let (mut input, before) = match opened {
        Ok(x) => x,
        Err(e) => return Ok(source_error(&e)),
    };
    if !before.is_file() {
        return Ok(CopyResult::SourceError);
    }
    let _ = rustix::fs::fadvise(&input, 0, 0, Advice::Sequential);
    // Private files stay private while they are being written.
    let mut output = OpenOptions::new().write(true).create(true).truncate(true).mode(if mode.is_some() { 0o600 } else { 0o666 }).open(temp)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; SIZE];
    let mut total = 0u64;
    loop {
        if cancelled(cancel) {
            return Err(Fail::Cancelled);
        }
        let n = match input.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Ok(source_error(&e)),
        };
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        total += n as u64;
        // The second half is reading it back.
        copied(n as u64 / 2);
    }
    // Without this, pulling the drive could leave a file of the right size but without its content.
    output.sync_all()?;
    drop(output);
    match fs::symlink_metadata(source) {
        Ok(now) if total == before.len() && now.len() == before.len() && (now.mtime(), now.mtime_nsec()) == (before.mtime(), before.mtime_nsec()) => {}
        Ok(_) => return Ok(CopyResult::Changed),
        Err(e) => return Ok(source_error(&e)),
    }
    hook(temp);
    if hash_of(temp, true, cancel, &mut |n| copied(n / 2))? != <[u8; 32]>::from(hash.finalize()) {
        return Ok(CopyResult::Damaged);
    }
    if let Some(m) = mode {
        // FAT and many network devices do not know permissions; they are noted in the backup anyway.
        let _ = fs::set_permissions(temp, fs::Permissions::from_mode(m));
    }
    let wanted = FileMeta::of(&before).modified;
    let _ = set_time(temp, before.mtime(), before.mtime_nsec());
    // Some old dates are refused, others silently changed.
    if !near(FileMeta::of(&fs::metadata(temp)?).modified, wanted) {
        let s = storable(wanted);
        set_time(temp, s.div_euclid(1000), 0)?;
    }
    Ok(CopyResult::Ok)
}

pub fn set_time(path: &Path, secs: i64, nanos: i64) -> io::Result<()> {
    let t = Timespec { tv_sec: secs, tv_nsec: nanos };
    Ok(rustix::fs::utimensat(rustix::fs::CWD, path, &Timestamps { last_access: t, last_modification: t }, rustix::fs::AtFlags::empty())?)
}

/// Checksum of a file. With `direct` it comes from the drive itself and not from the memory of the PC.
pub fn hash_of(path: &Path, direct: bool, cancel: &Cancel, read: &mut dyn FnMut(u64)) -> Result<[u8; 32], Fail> {
    if direct {
        match read_direct(path, cancel, read) {
            // Not every file system offers it.
            Err(Fail::Target(e)) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::EOPNOTSUPP)) => {}
            r => return r,
        }
    }
    let file = File::open(path)?;
    if direct {
        // Next best: ask the kernel to forget what it has in memory.
        let _ = rustix::fs::fadvise(&file, 0, 0, Advice::DontNeed);
    }
    digest(&file, &mut vec![0u8; SIZE], false, cancel, read)
}

fn read_direct(path: &Path, cancel: &Cancel, read: &mut dyn FnMut(u64)) -> Result<[u8; 32], Fail> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_DIRECT).open(path)?;
    // Reading past the cache needs a buffer that starts at a page.
    let mut memory = vec![0u8; SIZE + PAGE];
    let start = memory.as_ptr().align_offset(PAGE);
    digest(&file, &mut memory[start..start + SIZE], true, cancel, read)
}

fn digest(file: &File, buffer: &mut [u8], pages: bool, cancel: &Cancel, read: &mut dyn FnMut(u64)) -> Result<[u8; 32], Fail> {
    let mut hash = Sha256::new();
    let mut at = 0u64;
    loop {
        if cancelled(cancel) {
            return Err(Fail::Cancelled);
        }
        let n = match file.read_at(buffer, at) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        hash.update(&buffer[..n]);
        read(n as u64);
        at += n as u64;
        // Only the end of the file is not a multiple of a page.
        if n == 0 || pages && n % PAGE != 0 {
            return Ok(hash.finalize().into());
        }
    }
}

/// FAT and exFAT know no dates before 1980 and after 2107.
fn storable(ms: i64) -> i64 {
    ms.clamp(315_619_200_000, 4_354_732_800_000)
}

pub fn near(a: i64, b: i64) -> bool {
    a.saturating_sub(b).saturating_abs() <= 2000
}

/// Same size and date. FAT stores local time, so there a clock change shifts every file by an hour.
pub fn same(a: &FileMeta, b: &FileMeta, fat: bool) -> bool {
    a.size == b.size
        && (near(a.modified, b.modified) || near(storable(a.modified), b.modified) || fat && (a.modified.saturating_sub(b.modified).saturating_abs() - 3_600_000).abs() <= 2000)
}

/// Marks a copy as outdated, so every run tries again until it works.
pub(crate) fn outdate(path: &Path) {
    let _ = set_time(path, storable(0) / 1000, 0);
}

/// True if there is anything, also a link that leads nowhere.
pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Moves a file, but never over another one. A plain rename on Linux would replace it without asking.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(rustix::fs::CWD, from, rustix::fs::CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(rustix::io::Errno::EXIST) => Err(ErrorKind::AlreadyExists.into()),
        // Not every file system offers it.
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::OPNOTSUPP) => {
            if exists(to) {
                return Err(ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        Err(e) => Err(e.into()),
    }
}

/// Creates `dir` below `base`. If `base` is gone, the drive is too: then nothing may be written to the empty mount point.
pub fn make_dirs(base: &Path, dir: &Path) -> io::Result<()> {
    if !base.is_dir() {
        return Err(ErrorKind::NotFound.into());
    }
    fs::create_dir_all(dir)
}

pub fn try_delete(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(size: u64, modified: i64) -> FileMeta {
        FileMeta { size, modified, mode: 0o644 }
    }

    #[test]
    fn time_comparison() {
        let t = 1_767_225_600_000;
        for (seconds, fat, is_same) in [(3600, true, true), (3600, false, false), (1, false, true), (60, true, false)] {
            assert_eq!(same(&m(1, t), &m(1, t + seconds * 1000), fat), is_same, "{seconds} {fat}");
        }
        // Dates FAT cannot store do not look changed every day.
        assert!(same(&m(1, 0), &m(1, 315_619_200_000), true));
        assert!(same(&m(1, i64::MAX), &m(1, 4_354_732_800_000), true));
    }
}
