//! Reads drives and folders the way a Linux desktop sees them: mount table, sysfs, udev and the XDG folders.

use crate::models::{known, NetPlace};
use crate::paths::{normalize, Access, DriveEntry, DriveKind, Pc};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
struct Mount {
    point: PathBuf,
    /// Part of the file system that is mounted. Not `/` for bind mounts and subvolumes.
    part: String,
    format: String,
    source: String,
}

/// Spaces and the like are written as `\040` in the mount table.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i] == b'\\').then(|| s.get(i + 1..i + 4)).flatten().and_then(|o| u8::from_str_radix(o, 8).ok()) {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_mounts(table: &str) -> Vec<Mount> {
    table
        .lines()
        .filter_map(|l| {
            let (left, right) = l.split_once(" - ")?;
            let mut left = left.split(' ').skip(3);
            let (part, point) = (left.next()?, left.next()?);
            let mut right = right.split(' ');
            Some(Mount { point: unescape(point).into(), part: unescape(part), format: right.next()?.into(), source: unescape(right.next()?) })
        })
        .collect()
}

fn mounts() -> Vec<Mount> {
    parse_mounts(&fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())
}

pub fn mount_points() -> HashSet<PathBuf> {
    mounts().into_iter().map(|m| m.point).collect()
}

/// True if `path` lies on a drive that is mounted somewhere below `folder`.
pub fn mount_between(folder: &Path, path: &Path) -> bool {
    let (folder, path) = (normalize(folder), normalize(path));
    mount_points().iter().any(|m| path.starts_with(m) && m.starts_with(&folder) && *m != folder)
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_string())
}

/// The sysfs folder of a block device such as `8:1`.
fn sys(dev: u64) -> Option<PathBuf> {
    fs::canonicalize(format!("/sys/dev/block/{}:{}", libc::major(dev), libc::minor(dev))).ok()
}

/// The physical disks behind a device. Encrypted and combined drives are followed down.
fn disks(sys: &Path, depth: usize) -> Vec<PathBuf> {
    let whole = if sys.join("partition").exists() { sys.parent().unwrap_or(sys) } else { sys };
    if depth > 8 {
        return vec![];
    }
    // An image file is as good as the disk it lies on.
    if let Some(file) = read(whole.join("loop/backing_file")) {
        return fs::metadata(&file).ok().map(|m| m.dev()).and_then(|d| device_of(Path::new(&file), d)).and_then(self::sys).map(|s| disks(&s, depth + 1)).unwrap_or_default();
    }
    let below: Vec<PathBuf> = fs::read_dir(whole.join("slaves")).into_iter().flatten().flatten().filter_map(|e| fs::canonicalize(e.path()).ok()).collect();
    if below.is_empty() { vec![whole.to_path_buf()] } else { below.iter().flat_map(|b| disks(b, depth + 1)).collect() }
}

/// The block device a path is on. btrfs and others report a made-up number, then the mount table knows better.
fn device_of(path: &Path, dev: u64) -> Option<u64> {
    if libc::major(dev) != 0 {
        return Some(dev);
    }
    let path = crate::paths::real(path);
    let m = mounts().into_iter().filter(|m| path.starts_with(&m.point)).max_by_key(|m| m.point.components().count())?;
    block_device(&m.source)
}

fn block_device(source: &str) -> Option<u64> {
    if !source.starts_with("/dev/") {
        return None;
    }
    fs::metadata(source).ok().map(|m| m.rdev()).filter(|d| *d != 0)
}

/// What udev found out about a device.
fn udev(dev: u64) -> HashMap<String, String> {
    fs::read_to_string(format!("/run/udev/data/b{}:{}", libc::major(dev), libc::minor(dev)))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("E:")?.split_once('=').map(|(k, v)| (k.into(), v.into())))
        .collect()
}

/// udev writes a space in a label as `\x20`.
fn unhex(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match s.get(i..i + 4).filter(|x| x.starts_with("\\x")).and_then(|x| u8::from_str_radix(&x[2..], 16).ok()) {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).trim().to_string()
}

fn uuid_from_links(dev: u64) -> Option<String> {
    fs::read_dir("/dev/disk/by-uuid").ok()?.flatten().find(|e| fs::metadata(e.path()).is_ok_and(|m| m.rdev() == dev))?.file_name().into_string().ok()
}

fn is_usb(disk: &Path) -> bool {
    disk.to_string_lossy().contains("/usb")
}

fn kind_of(disks: &[PathBuf]) -> DriveKind {
    let removable = disks.iter().any(|d| read(d.join("removable")).as_deref() == Some("1"));
    // Memory cards in a built-in reader are not on the USB bus, but behave like a stick.
    let card = disks.iter().any(|d| d.file_name().is_some_and(|n| n.to_string_lossy().starts_with("mmcblk")) && read(d.join("device/type")).as_deref() == Some("SD"));
    match (disks.iter().any(|d| is_usb(d)), removable) {
        _ if card => DriveKind::UsbStick,
        (true, true) => DriveKind::UsbStick,
        (true, false) => DriveKind::External,
        (false, true) => DriveKind::UsbStick,
        _ => DriveKind::Internal,
    }
}

/// Places that belong to the system. They are never offered for a backup.
fn is_system(point: &Path) -> bool {
    const TREES: [&str; 15] = ["/boot", "/efi", "/usr", "/var", "/tmp", "/etc", "/nix", "/snap", "/sysroot", "/sys", "/proc", "/dev", "/opt", "/root", "/ostree"];
    point == Path::new("/") || point == Path::new("/home") || TREES.iter().any(|t| point.starts_with(t)) || point.starts_with("/run") && !point.starts_with("/run/media")
}

/// Size, free space and whether this user may write.
pub fn space(root: &Path) -> Option<(u64, u64, Access)> {
    let s = rustix::fs::statvfs(root).ok()?;
    let own = root.join(crate::set::CONTAINER);
    let place = if own.is_dir() { &own } else { root };
    let access = if s.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY) {
        Access::ReadOnly
    } else if rustix::fs::access(place, rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK).is_ok() {
        Access::Ok
    } else {
        Access::Denied
    };
    Some((s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize, access))
}

/// The folders of the desktop, for example `XDG_PICTURES_DIR="$HOME/Pictures"`.
fn user_dirs(home: &Path, text: &str) -> HashMap<String, PathBuf> {
    text.lines()
        .filter_map(|l| {
            let (key, value) = l.trim().strip_prefix("XDG_")?.split_once("_DIR=")?;
            let value = value.trim().trim_matches('"').replace("\\\"", "\"");
            let path = match value.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(value),
            };
            // Pointing at the home folder is how such a folder is switched off.
            (path.is_absolute() && normalize(&path) != normalize(home)).then(|| (key.to_string(), normalize(&path)))
        })
        .collect()
}

#[derive(Default)]
pub struct LinuxPc;

impl Pc for LinuxPc {
    fn name(&self) -> String {
        let n = read("/etc/hostname").or_else(|| read("/proc/sys/kernel/hostname")).unwrap_or_default();
        if n.is_empty() { "linux".into() } else { n }
    }

    fn home(&self) -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute()).unwrap_or_else(|| "/".into())
    }

    fn known_path(&self, kind: &str) -> PathBuf {
        let home = self.home();
        let (key, usual) = match kind {
            known::DESKTOP => ("DESKTOP", "Desktop"),
            known::DOCUMENTS => ("DOCUMENTS", "Documents"),
            known::PICTURES => ("PICTURES", "Pictures"),
            known::VIDEOS => ("VIDEOS", "Videos"),
            known::MUSIC => ("MUSIC", "Music"),
            _ => return home,
        };
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|c| c.is_absolute()).unwrap_or_else(|| home.join(".config"));
        let text = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
        user_dirs(&home, &text).remove(key).unwrap_or_else(|| home.join(usual))
    }

    fn drives(&self) -> Vec<DriveEntry> {
        let mut seen = HashSet::new();
        let mut list = vec![];
        for m in mounts() {
            // Part of a drive mounted a second time. Only btrfs uses this for whole areas of its own.
            if is_system(&m.point) || m.part != "/" && m.format != "btrfs" || matches!(m.format.as_str(), "squashfs" | "iso9660" | "udf" | "erofs") {
                continue;
            }
            let Some(dev) = block_device(&m.source) else { continue };
            if !seen.insert(dev) {
                continue;
            }
            let (Some((size, free, access)), Some(sys)) = (space(&m.point), sys(dev)) else { continue };
            let disks = disks(&sys, 0);
            let about = udev(dev);
            let uuid = about.get("ID_FS_UUID").cloned().or_else(|| uuid_from_links(dev));
            let folder = m.point.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let label = about.get("ID_FS_LABEL_ENC").map(|l| unhex(l)).filter(|l| !l.is_empty()).unwrap_or_else(|| if Some(&folder) == uuid.as_ref() { String::new() } else { folder });
            list.push(DriveEntry {
                id: uuid.map(|u| format!("uuid:{u}")).unwrap_or_else(|| format!("dev:{}", m.source)),
                kind: kind_of(&disks),
                disks: names(&disks),
                root: m.point,
                label,
                format: m.format,
                size,
                free,
                access,
            });
        }
        list
    }

    fn has_unformatted(&self) -> bool {
        fs::read_dir("/sys/block").into_iter().flatten().flatten().filter_map(|e| fs::canonicalize(e.path()).ok()).any(|d| {
            let empty = !fs::read_dir(&d).into_iter().flatten().flatten().any(|p| p.path().join("partition").exists());
            let size = read(d.join("size")).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let Some((major, minor)) = read(d.join("dev")).and_then(|s| s.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))) else { return false };
            let about = udev(libc::makedev(major, minor));
            is_usb(&d) && empty && size > 0 && !about.is_empty() && !about.contains_key("ID_FS_TYPE") && !about.contains_key("ID_PART_TABLE_TYPE")
        })
    }

    fn share(&self, _: &NetPlace) -> Option<DriveEntry> {
        None
    }

    fn disks_of(&self, path: &Path) -> Vec<String> {
        // A folder that does not exist yet will be on the disk of the one above.
        let Some(m) = path.ancestors().find_map(|p| fs::metadata(p).ok()) else { return vec![] };
        device_of(path, m.dev()).and_then(sys).map(|s| names(&disks(&s, 0))).unwrap_or_default()
    }
}

fn names(disks: &[PathBuf]) -> Vec<String> {
    let mut n: Vec<String> = disks.iter().filter_map(|d| Some(d.file_name()?.to_string_lossy().into_owned())).collect();
    n.sort();
    n.dedup();
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_mount_table() {
        let t = "36 25 8:17 / /media/anna/My\\040Drive rw,nosuid shared:1 - ext4 /dev/sdb1 rw\n37 25 0:50 /@home /home rw - btrfs /dev/nvme0n1p2 rw,subvol=/@home\n";
        let m = parse_mounts(t);
        assert_eq!(m[0].point, Path::new("/media/anna/My Drive"));
        assert_eq!((m[0].format.as_str(), m[0].source.as_str(), m[0].part.as_str()), ("ext4", "/dev/sdb1", "/"));
        assert_eq!((m[1].part.as_str(), m[1].source.as_str()), ("/@home", "/dev/nvme0n1p2"));
    }

    #[test]
    fn system_places_are_not_offered() {
        for p in ["/", "/home", "/boot/efi", "/snap/core/1", "/run/user/1000/doc", "/var/lib/docker"] {
            assert!(is_system(Path::new(p)), "{p}");
        }
        for p in ["/media/anna/X", "/run/media/anna/X", "/mnt/data", "/data"] {
            assert!(!is_system(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn reads_the_folders_of_the_desktop() {
        let d = user_dirs(Path::new("/home/anna"), "# x\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\nXDG_MUSIC_DIR=\"$HOME/\"\nXDG_VIDEOS_DIR=\"/data/Videos\"\n");
        assert_eq!(d["DESKTOP"], Path::new("/home/anna/Schreibtisch"));
        assert_eq!(d["VIDEOS"], Path::new("/data/Videos"));
        assert!(!d.contains_key("MUSIC"));
    }

    #[test]
    fn labels() {
        assert_eq!(unhex("Backup\\x20Drive"), "Backup Drive");
        assert_eq!(unhex("Büro"), "Büro");
    }
}
