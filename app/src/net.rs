//! Storage in the home network. The desktop itself (GVfs) connects and keeps the login in its keyring; the app stores no password.

use backup_core::linux::{space, LinuxPc};
use backup_core::models::NetPlace;
use backup_core::paths::{DriveEntry, DriveKind, Pc};
use gtk::gio::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The port of file sharing (SMB).
const SMB: u16 = 445;

#[derive(Clone, Debug, PartialEq)]
pub struct NetDevice {
    /// How it is addressed, for example `nas.local` or `fritz.box`
    pub host: String,
    pub name: String,
}

#[derive(Clone)]
pub struct Login {
    pub user: String,
    pub password: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError { Denied, Unreachable, NotFound }

/// NoDates: the device does not keep the date of a file, so every file would look changed every day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceResult { Ok, NotFound, ReadOnly, NoDates, ThisPc }

/// Called from worker threads. Replaced in the demo.
pub trait Network: Send + Sync {
    /// Reports every device until nothing more answers.
    fn discover(&self, found: &dyn Fn(NetDevice));
    fn is_there(&self, host: &str) -> bool;
    fn folders(&self, host: &str, login: Option<Login>) -> Result<Vec<String>, NetError>;
    /// Connects a folder. The desktop remembers the login, so it also works after a restart.
    fn open(&self, host: &str, folder: &str, login: Option<Login>) -> Result<DriveEntry, NetError>;
    fn try_out(&self, host: &str, root: &Path) -> PlaceResult {
        if is_this_pc(host) { PlaceResult::ThisPc } else { try_out(root) }
    }
}

pub fn uri(host: &str, folder: &str) -> String {
    let mut u = format!("smb://{host}/");
    let parts: Vec<String> = folder.split('/').filter(|p| !p.is_empty()).map(|p| glib::Uri::escape_string(p, None::<&str>, true).to_string()).collect();
    u.push_str(&parts.join("/"));
    u
}

fn addresses(host: &str) -> Vec<SocketAddr> {
    (host, SMB).to_socket_addrs().map(|a| a.collect()).unwrap_or_default()
}

/// Asks first, because connecting waits long for a device that is off.
pub fn answers(host: &str, patience: Duration) -> bool {
    // Looking up a name has no time limit of its own.
    let (tx, rx) = std::sync::mpsc::channel();
    let host = host.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(addresses(&host).iter().any(|a| TcpStream::connect_timeout(a, patience).is_ok()));
    });
    rx.recv_timeout(patience * 2).unwrap_or(false)
}

fn is_this_pc(host: &str) -> bool {
    // Only an address of this PC can be used here.
    host.eq_ignore_ascii_case(&LinuxPc.name()) || addresses(host).iter().any(|a| UdpSocket::bind((a.ip(), 0)).is_ok())
}

/// Tries out what a backup needs: writing, renaming, keeping dates and deleting.
pub fn try_out(root: &Path) -> PlaceResult {
    if !root.is_dir() {
        return PlaceResult::NotFound;
    }
    let (a, b) = (root.join("~lb-test-1"), root.join("~lb-test-2"));
    let work = || -> std::io::Result<bool> {
        std::fs::write(&a, b"test")?;
        std::fs::rename(&a, &b)?;
        let wanted = 1_600_000_000;
        let _ = backup_core::copy::set_time(&b, wanted, 0);
        let kept = std::os::unix::fs::MetadataExt::mtime(&std::fs::metadata(&b)?);
        Ok((kept - wanted).abs() <= 2)
    };
    let result = work();
    let _ = std::fs::remove_file(&a);
    let gone = std::fs::remove_file(&b).is_ok();
    match result {
        Ok(true) if gone => PlaceResult::Ok,
        Ok(false) => PlaceResult::NoDates,
        _ => PlaceResult::ReadOnly,
    }
}

/// Mounts an address and waits for it. Needs a thread that is not that of the window.
fn mount(uri: &str, login: Option<Login>) -> Result<(), NetError> {
    let has_login = login.is_some();
    // Somebody is there and may have to unlock the keyring first.
    let patience = if has_login { 120 } else { 25 };
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let main = glib::MainLoop::new(Some(&context), false);
            let result = Rc::new(RefCell::new(Err(NetError::Unreachable)));
            let asked = Rc::new(Cell::new(0i32));
            let op = gio::MountOperation::new();
            {
                let asked = asked.clone();
                op.connect_ask_password(move |op, _, _, domain, _| {
                    asked.set(asked.get() + 1);
                    match &login {
                        Some(l) if asked.get() == 1 => {
                            op.set_username(Some(&l.user));
                            op.set_password(Some(&l.password));
                            op.set_domain(Some(if domain.is_empty() { "WORKGROUP" } else { domain }));
                            op.set_password_save(gio::PasswordSave::Permanently);
                            op.reply(gio::MountOperationResult::Handled);
                        }
                        // Asked again: it was wrong. Or nothing is known yet.
                        _ => op.reply(gio::MountOperationResult::Aborted),
                    }
                });
            }
            let stop = gio::Cancellable::new();
            let (done, finish) = (result.clone(), main.clone());
            gio::File::for_uri(uri).mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&op), Some(&stop), move |r| {
                *done.borrow_mut() = match r {
                    Ok(()) => Ok(()),
                    Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => Ok(()),
                    Err(e) if e.matches(gio::IOErrorEnum::NotFound) => Err(NetError::NotFound),
                    Err(e) if asked.get() > has_login as i32 || e.matches(gio::IOErrorEnum::PermissionDenied) => Err(NetError::Denied),
                    // The login was accepted, so it is about the folder.
                    Err(_) if asked.get() > 0 => Err(NetError::NotFound),
                    Err(_) => Err(NetError::Unreachable),
                };
                finish.quit();
            });
            let source = glib::timeout_source_new_seconds(patience, None, glib::Priority::DEFAULT, move || {
                stop.cancel();
                glib::ControlFlow::Break
            });
            source.attach(Some(&context));
            main.run();
            source.destroy();
            let r = *result.borrow();
            r
        })
        .unwrap_or(Err(NetError::Unreachable))
}

fn entry(uri: &str) -> Option<DriveEntry> {
    let file = gio::File::for_uri(uri);
    let root: PathBuf = file.path()?;
    // Listing it shows whether the connection still works.
    std::fs::read_dir(&root).ok()?.next().transpose().ok()?;
    let (mut size, mut free, access) = space(&root)?;
    if size == 0 {
        let i = file.query_filesystem_info("filesystem::size,filesystem::free", gio::Cancellable::NONE).ok()?;
        (size, free) = (i.attribute_uint64("filesystem::size"), i.attribute_uint64("filesystem::free"));
    }
    // GVfs writes the name of its own folder in small letters, so take the one that was asked for.
    let label = uri.trim_end_matches('/').rsplit('/').next().and_then(|n| glib::Uri::unescape_string(n, None::<&str>)).map(|n| n.to_string()).unwrap_or_default();
    Some(DriveEntry { root, id: uri.into(), label, kind: DriveKind::Network, format: "smb".into(), size, free, disks: vec![], access })
}

/// This PC including its places in the network.
pub struct DesktopPc;

impl Pc for DesktopPc {
    fn name(&self) -> String {
        LinuxPc.name()
    }
    fn home(&self) -> PathBuf {
        LinuxPc.home()
    }
    fn known_path(&self, kind: &str) -> PathBuf {
        LinuxPc.known_path(kind)
    }
    fn drives(&self) -> Vec<DriveEntry> {
        LinuxPc.drives()
    }
    fn has_unformatted(&self) -> bool {
        LinuxPc.has_unformatted()
    }
    fn disks_of(&self, path: &Path) -> Vec<String> {
        LinuxPc.disks_of(path)
    }
    fn share(&self, place: &NetPlace) -> Option<DriveEntry> {
        if !answers(&place.host, Duration::from_millis(2500)) {
            return None;
        }
        mount(&place.root, None).ok()?;
        entry(&place.root)
    }
    fn mount(&self, id: &str) -> bool {
        let Some(uuid) = id.strip_prefix("uuid:").filter(|u| u.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) else { return false };
        let device = format!("/dev/disk/by-uuid/{uuid}");
        Path::new(&device).exists() && std::process::Command::new("udisksctl").args(["mount", "--no-user-interaction", "-b", &device]).output().is_ok_and(|o| o.status.success())
    }
}

pub struct HomeNetwork;

impl Network for HomeNetwork {
    fn is_there(&self, host: &str) -> bool {
        answers(host, Duration::from_millis(3000))
    }

    fn folders(&self, host: &str, login: Option<Login>) -> Result<Vec<String>, NetError> {
        let root = uri(host, "");
        mount(&root, login)?;
        let list = gio::File::for_uri(&root).enumerate_children("standard::name,standard::display-name", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
        let mut names: Vec<String> = list.map_err(|e| if e.matches(gio::IOErrorEnum::PermissionDenied) { NetError::Denied } else { NetError::NotFound })?.flatten().map(|i| i.display_name().to_string()).collect();
        // These are for administrators and printers.
        names.retain(|n| !n.ends_with('$') && !n.is_empty());
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    }

    fn open(&self, host: &str, folder: &str, login: Option<Login>) -> Result<DriveEntry, NetError> {
        let u = uri(host, folder);
        mount(&u, login)?;
        entry(&u).ok_or(NetError::NotFound)
    }

    /// Asks the network who offers folders, the way Linux, Windows and Apple devices do it, and looks at the router and at
    /// devices this PC knows already. It does not try out all addresses, which would be rude in a foreign network.
    fn discover(&self, found: &dyn Fn(NetDevice)) {
        let start = Instant::now();
        let (tx, rx) = std::sync::mpsc::channel::<IpAddr>();
        let links = links();
        for l in &links {
            let (tx, own) = (tx.clone(), l.address);
            std::thread::spawn(move || ask(own, &|ip| {
                let _ = tx.send(IpAddr::V4(ip));
            }));
        }
        for ip in routers().into_iter().chain(neighbours()) {
            let _ = tx.send(IpAddr::V4(ip));
        }
        drop(tx);
        let (named_tx, named_rx) = std::sync::mpsc::channel::<NetDevice>();
        let (mut seen, mut names) = (HashSet::new(), HashSet::new());
        let mut asking = true;
        let mut open = Some(named_tx);
        while start.elapsed() < Duration::from_secs(9) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(IpAddr::V4(ip)) if seen.len() < 100 && links.iter().any(|l| l.reaches(ip)) && seen.insert(ip) => {
                    if let Some(tx) = open.clone() {
                        std::thread::spawn(move || {
                            if TcpStream::connect_timeout(&(ip, SMB).into(), Duration::from_secs(2)).is_ok() {
                                let _ = tx.send(name_of(ip));
                            }
                        });
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) if asking => {
                    asking = false;
                    open = None;
                }
                _ => {}
            }
            loop {
                match named_rx.try_recv() {
                    Ok(d) => {
                        if names.insert(d.host.clone()) {
                            found(d);
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            }
            if !asking {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

struct Link {
    address: Ipv4Addr,
    mask: u32,
}
impl Link {
    fn reaches(&self, ip: Ipv4Addr) -> bool {
        ip != self.address && u32::from(ip) & self.mask == u32::from(self.address) & self.mask
    }
}

/// Connections of this PC to a home network.
fn links() -> Vec<Link> {
    let mut list = vec![];
    let mut all: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list that stays valid until freeifaddrs; addresses are only read after a check of their family.
    unsafe {
        if libc::getifaddrs(&mut all) != 0 {
            return list;
        }
        let mut next = all;
        while let Some(i) = next.as_ref() {
            next = i.ifa_next;
            let up = i.ifa_flags & libc::IFF_UP as u32 != 0 && i.ifa_flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) as u32 == 0;
            if !up || i.ifa_addr.is_null() || i.ifa_netmask.is_null() || (*i.ifa_addr).sa_family as i32 != libc::AF_INET {
                continue;
            }
            let read = |a: *const libc::sockaddr| Ipv4Addr::from(u32::from_be((*(a as *const libc::sockaddr_in)).sin_addr.s_addr));
            let (address, mask) = (read(i.ifa_addr), read(i.ifa_netmask));
            if address.is_private() {
                list.push(Link { address, mask: mask.into() });
            }
        }
        libc::freeifaddrs(all);
    }
    list
}

fn routers() -> Vec<Ipv4Addr> {
    let table = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    table.lines().skip(1).filter_map(|l| l.split_whitespace().nth(2)).filter_map(|g| u32::from_str_radix(g, 16).ok()).filter(|g| *g != 0).map(|g| Ipv4Addr::from(u32::from_be(g))).filter(|ip| ip.is_private()).collect()
}

fn neighbours() -> Vec<Ipv4Addr> {
    let table = std::fs::read_to_string("/proc/net/arp").unwrap_or_default();
    table.lines().skip(1).filter_map(|l| l.split_whitespace().next()?.parse().ok()).collect()
}

/// Asks all devices at once, by the ways of Bonjour/Avahi and of Windows.
fn ask(from: Ipv4Addr, answer: &dyn Fn(Ipv4Addr)) {
    let Ok(udp) = UdpSocket::bind((from, 0)) else { return };
    let _ = udp.set_read_timeout(Some(Duration::from_millis(200)));
    let bonjour = b"\0\0\0\0\0\x01\0\0\0\0\0\0\x04_smb\x04_tcp\x05local\0\0\x0c\0\x01";
    let id = glib::uuid_string_random();
    let windows = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><soap:Envelope xmlns:soap="http://www.w3.org/2003/05/soap-envelope" xmlns:wsa="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:wsd="http://schemas.xmlsoap.org/ws/2005/04/discovery"><soap:Header><wsa:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</wsa:To><wsa:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</wsa:Action><wsa:MessageID>urn:uuid:{id}</wsa:MessageID></soap:Header><soap:Body><wsd:Probe /></soap:Body></soap:Envelope>"#
    );
    let mut buffer = [0u8; 9000];
    // Datagrams get lost, so ask more than once.
    for _ in 0..3 {
        let _ = udp.send_to(bonjour, (Ipv4Addr::new(224, 0, 0, 251), 5353));
        let _ = udp.send_to(windows.as_bytes(), (Ipv4Addr::new(239, 255, 255, 250), 3702));
        let sent = Instant::now();
        while sent.elapsed() < Duration::from_millis(1300) {
            if let Ok((_, SocketAddr::V4(a))) = udp.recv_from(&mut buffer) {
                answer(*a.ip());
            }
        }
    }
}

fn leads_to(name: &str, ip: Ipv4Addr) -> bool {
    addresses(name).iter().any(|a| a.ip() == IpAddr::V4(ip))
}

fn name_of(ip: Ipv4Addr) -> NetDevice {
    use gio::prelude::ResolverExt;
    let plain = || NetDevice { host: ip.to_string(), name: ip.to_string() };
    let Ok(address) = gio::InetAddress::from_string(&ip.to_string()).ok_or(()) else { return plain() };
    let name = gio::Resolver::default().lookup_by_address(&address, gio::Cancellable::NONE).map(|n| n.trim_end_matches('.').to_string()).unwrap_or_default();
    if name.is_empty() || name.parse::<IpAddr>().is_ok() {
        return if leads_to("fritz.box", ip) { NetDevice { host: "fritz.box".into(), name: "FRITZ!Box".into() } } else { plain() };
    }
    if name.to_lowercase().contains("fritz") {
        return NetDevice { host: if leads_to("fritz.box", ip) { "fritz.box".into() } else { ip.to_string() }, name: "FRITZ!Box".into() };
    }
    // The address of a device may change, its name does not. But the name has to lead back to it.
    let label = name.split('.').next().unwrap_or(&name).to_string();
    let host = [format!("{label}.local"), name.clone(), label.clone()].into_iter().find(|n| leads_to(n, ip)).unwrap_or(ip.to_string());
    NetDevice { host, name: label }
}

/// Understands `smb://nas/Backup`, `\\nas\Backup` and just `nas`.
pub fn parse_address(text: &str) -> Option<(String, Option<String>)> {
    let s = text.trim().replace('\\', "/");
    let s = s.strip_prefix("smb:").or_else(|| s.strip_prefix("SMB:")).unwrap_or(&s).trim_matches('/').to_string();
    let (host, folder) = s.split_once('/').map(|(h, f)| (h.to_string(), f.trim_matches('/').to_string())).unwrap_or((s.clone(), String::new()));
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || "\":*?<>|@%#".contains(c)) || folder.split('/').any(|p| p == ".." || p == ".") {
        return None;
    }
    Some((host, Some(folder).filter(|f| !f.is_empty())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_people_type() {
        let ok = |h: &str, f: Option<&str>| Some((h.to_string(), f.map(str::to_string)));
        assert_eq!(parse_address(" smb://nas/Backup/ "), ok("nas", Some("Backup")));
        assert_eq!(parse_address("\\\\NAS\\Backup\\Anna"), ok("NAS", Some("Backup/Anna")));
        assert_eq!(parse_address("fritz.box"), ok("fritz.box", None));
        for bad in ["", "//", "a nas", "http://x", "nas/../x"] {
            assert_eq!(parse_address(bad), None, "{bad}");
        }
        assert_eq!(uri("nas", "My Files/ä"), "smb://nas/My%20Files/ä");
    }

    #[test]
    fn unknown_device_answers_quickly() {
        let time = Instant::now();
        assert!(!answers("no-such-host-4711", Duration::from_secs(2)));
        assert!(time.elapsed() < Duration::from_secs(6));
        assert!(is_this_pc("localhost"));
    }

    #[test]
    fn trying_out_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("lbtry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(try_out(&dir), PlaceResult::Ok);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(try_out(&dir), PlaceResult::NotFound);
    }
}

/// Needs a Samba server on this PC with the user "nas", password "secret" and the folders "Backup" and "Read only":
/// `dbus-run-session -- cargo test -p my-backup samba -- --ignored`
#[cfg(test)]
#[test]
#[ignore]
fn samba() {
    let n = HomeNetwork;
    let login = |p: &str| Some(Login { user: "nas".into(), password: p.into() });
    assert!(n.is_there("localhost"));
    assert_eq!(n.open("localhost", "Backup", None).unwrap_err(), NetError::Denied);
    assert_eq!(n.open("localhost", "Backup", login("wrong")).unwrap_err(), NetError::Denied);
    let names = n.folders("localhost", login("secret")).unwrap();
    assert!(names.contains(&"Backup".to_string()) && names.iter().all(|x| !x.ends_with('$')), "{names:?}");
    assert_eq!(n.open("localhost", "Does not exist", login("secret")).unwrap_err(), NetError::NotFound);
    let d = n.open("localhost", "Backup", login("secret")).unwrap();
    println!("{d:?}");
    assert!(d.size > d.free && d.free > 0 && d.label == "Backup" && d.kind == DriveKind::Network);
    assert_eq!(n.try_out("localhost", &d.root), PlaceResult::ThisPc);
    assert_eq!(try_out(&d.root), PlaceResult::Ok);
    let r = n.open("localhost", "Read only", login("secret")).unwrap();
    assert_eq!(try_out(&r.root), PlaceResult::ReadOnly);
    // Later without asking, as the daily backup does it.
    let place = NetPlace { root: uri("localhost", "Backup"), name: "NAS".into(), host: "localhost".into() };
    assert_eq!(DesktopPc.share(&place).unwrap().root, d.root);
}
