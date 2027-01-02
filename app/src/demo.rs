//! A pretend PC for trying things out and for screenshots: `my-backup --demo /tmp/demo`.
//! Uses `PC/…` as home folder, every folder in `Drives/` as a drive ("E Backup drive") and `Network/NAS/Backup` as a folder in the network.
//! Never touches real data. `tools/make-demo.sh` creates such a folder.

use crate::net::{Login, NetDevice, NetError, Network};
use backup_core::models::{known, NetPlace};
use backup_core::paths::{Access, DriveEntry, DriveKind, Pc};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub struct DemoPc(pub PathBuf);

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).collect();
    all.sort();
    all
}

fn share(root: &Path, place: &str) -> Option<DriveEntry> {
    let dir = root.join("Network").join(place.strip_prefix("smb://")?);
    let label = dir.file_name()?.to_string_lossy().into_owned();
    dir.is_dir().then(|| DriveEntry { root: dir, id: place.into(), label, kind: DriveKind::Network, format: "smb".into(), size: 7450 << 30, free: 5350 << 30, disks: vec![], access: Access::Ok })
}

impl Pc for DemoPc {
    fn name(&self) -> String {
        "demo-pc".into()
    }
    fn home(&self) -> PathBuf {
        self.0.join("PC")
    }
    fn known_path(&self, kind: &str) -> PathBuf {
        if kind == known::REST { self.home() } else { self.home().join(kind) }
    }
    fn drives(&self) -> Vec<DriveEntry> {
        let dir = self.0.join("Drives");
        let all = names(&dir).into_iter().filter(|n| n.len() > 2);
        all.map(|n| {
            let (kind, size, free) = match &n[..1] {
                "D" => (DriveKind::Internal, 2000 << 30, 1240 << 30),
                "F" => (DriveKind::UsbStick, 64 << 30, 51 << 30),
                _ => (DriveKind::External, 2000 << 30, 1240 << 30),
            };
            DriveEntry { root: dir.join(&n), id: format!("uuid:{}", &n[..1]), label: n[2..].into(), kind, format: "ext4".into(), size, free, disks: vec![], access: Access::Ok }
        })
        .collect()
    }
    fn has_unformatted(&self) -> bool {
        self.0.join("Unformatted").is_dir()
    }
    fn share(&self, place: &NetPlace) -> Option<DriveEntry> {
        share(&self.0, &place.root)
    }
    fn disks_of(&self, _: &Path) -> Vec<String> {
        vec![]
    }
}

/// Every folder in `Network/` is a device, its folders are what it offers. The password is "demo".
pub struct DemoNetwork {
    root: PathBuf,
    signed_in: Mutex<HashSet<String>>,
}
impl DemoNetwork {
    pub fn new(root: PathBuf) -> Self {
        Self { root, signed_in: Default::default() }
    }
    fn check(&self, host: &str, login: Option<Login>) -> Result<(), NetError> {
        std::thread::sleep(Duration::from_millis(400));
        let mut all = self.signed_in.lock().unwrap();
        if login.is_some_and(|l| l.password == "demo") {
            all.insert(host.into());
        }
        if all.contains(host) { Ok(()) } else { Err(NetError::Denied) }
    }
}
impl Network for DemoNetwork {
    fn discover(&self, found: &dyn Fn(NetDevice)) {
        for n in names(&self.root.join("Network")) {
            std::thread::sleep(Duration::from_millis(500));
            found(NetDevice { host: n.clone(), name: n });
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    fn is_there(&self, host: &str) -> bool {
        self.root.join("Network").join(host).is_dir()
    }
    fn folders(&self, host: &str, login: Option<Login>) -> Result<Vec<String>, NetError> {
        self.check(host, login)?;
        Ok(names(&self.root.join("Network").join(host)))
    }
    fn open(&self, host: &str, folder: &str, login: Option<Login>) -> Result<DriveEntry, NetError> {
        self.check(host, login)?;
        share(&self.root, &format!("smb://{host}/{folder}")).ok_or(NetError::NotFound)
    }
    fn try_out(&self, _: &str, root: &Path) -> crate::net::PlaceResult {
        crate::net::try_out(root)
    }
}
