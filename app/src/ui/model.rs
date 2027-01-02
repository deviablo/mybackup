//! What the pages say. No widgets here.

use super::{Page, Ui};
use crate::art::{look, Icon, Layer, Mood};
use crate::l10n::{f, number, t};
use crate::net::NetDevice;
use crate::text;
use backup_core::models::*;
use backup_core::paths::{scan_source, DriveEntry, DriveKind};
use backup_core::service::{day, display_name, remind_after, DriveBlock};
use chrono::{Datelike, Duration, NaiveDate};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act { Cancel, Run, Go(Page), Renew, Explain, Autostart }

pub struct Hero {
    pub mood: Mood,
    pub icon: &'static str,
    pub head: String,
    pub sub: String,
    pub label: String,
    pub act: Act,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pick { Drive(String), Unlock(PathBuf), Device(NetDevice), Reconnect, Volume(String), Nothing }

/// Something a backup could go to. Tone: "", warning or accent.
#[derive(Clone, Debug, PartialEq)]
pub struct DriveCard {
    pub name: String,
    pub kind: String,
    pub note: String,
    pub tone: &'static str,
    pub on: bool,
    pub enabled: bool,
    pub icon: Icon,
    pub pick: Pick,
}

pub struct FolderTile {
    pub name: String,
    pub info: String,
    pub known: Option<&'static str>,
    pub alias: Option<String>,
    pub warn: bool,
    pub path: PathBuf,
}

fn known_kind(k: &str) -> Option<&'static str> {
    known::ALL.into_iter().find(|x| *x == k)
}

pub fn saved(l: &LogEntry) -> bool {
    matches!(l.outcome, Outcome::Ok | Outcome::NoChanges | Outcome::Hint | Outcome::Recovered)
}

pub fn chips(l: &LogEntry) -> Vec<(String, &'static str)> {
    if l.outcome == Outcome::NoChanges {
        return vec![];
    }
    if !saved(l) {
        return vec![(text::outcome(l), "warn")];
    }
    if l.outcome == Outcome::Recovered {
        return vec![(f("{0} brought back", &[&text::files(l.recovered)]), "new")];
    }
    let mut list = vec![];
    let mut add = |n: usize, text: String, kind| {
        if n > 0 {
            list.push((text, kind))
        }
    };
    add(l.new, f("{0:N0} new", &[&l.new]), "new");
    add(l.changed, f("{0:N0} changed", &[&l.changed]), "changed");
    add(l.deleted, f("{0:N0} deleted", &[&l.deleted]), "deleted");
    add(l.repaired, f("{0:N0} repaired", &[&l.repaired]), "changed");
    add(l.skipped, f("{0:N0} skipped", &[&l.skipped]), "warn");
    add(l.missing_folders.len(), t("Folder missing"), "warn");
    list
}

pub fn summary(l: &LogEntry) -> String {
    if l.outcome == Outcome::NoChanges {
        return t("Nothing new");
    }
    let c: Vec<String> = chips(l).into_iter().map(|c| c.0).collect();
    if c.is_empty() { t("Cleaned up") } else { c.join(", ") }
}

fn touched(l: &LogEntry) -> usize {
    l.new + l.changed + l.deleted + l.purged + l.skipped + l.recovered + l.repaired
}

impl Ui {
    // ---- Overview

    /// The user starts the backups and the last one is not long ago, so a missing drive is nothing to worry about.
    pub fn calm(&self) -> bool {
        self.s.config().manual && self.s.last_saved().is_some_and(|l| self.s.now() - l < remind_after())
    }

    pub fn hero(&self) -> Hero {
        const CHECK: &str = "object-select-symbolic";
        const WARN: &str = "dialog-warning-symbolic";
        const CLOCK: &str = "document-open-recent-symbolic";
        let (s, now) = (&self.s, self.s.now());
        let c = s.config().clone();
        let next = c.next_due.map(|n| text::when(n, now)).unwrap_or_default();
        let hero = |mood, icon, head: String, sub: String, label: String, act| Hero { mood, icon, head, sub, label, act };
        let bad = |icon, head, sub, label, act| hero(Mood::Bad, icon, head, sub, label, act);
        let folders = s.active_folders();
        let drive = &c.drive_name;

        if s.running() {
            return hero(Mood::Working, CHECK, t("Backing up"), self.run_text(), t("Stop"), Act::Cancel);
        }
        if folders.is_empty() {
            return bad("folder-symbolic", t("No folder selected"), String::new(), t("Choose folder"), Act::Go(Page::Folders));
        }
        if !self.st.borrow().looked {
            return hero(Mood::Good, CLOCK, t("One moment"), String::new(), t("Back up now"), Act::Run);
        }
        if s.empty_drive().is_some() {
            return bad(WARN, t("Backup not found"), f("The “Backup” folder is missing on {0}", &[drive]), t("Back up again"), Act::Renew);
        }
        let far = s.net_target();
        if !s.has_target() {
            if c.manual && c.last_state != RunState::Interrupted {
                let (mood, icon) = if self.calm() { (Mood::Away, CHECK) } else { (Mood::Missing, CLOCK) };
                let head = s.last_saved().map(|l| text::ago(l, now)).unwrap_or_else(|| t("Not backed up yet"));
                let sub = match &far {
                    None => f("{0} is not connected", &[drive]),
                    Some(n) => f("{0} cannot be reached", &[&n.name]),
                };
                return hero(mood, icon, head, sub, t("Back up now"), Act::Explain);
            }
            let (head, waiting) = match &far {
                Some(n) => (f("{0} not reachable", &[&n.name]), t("Normal while away, it continues at home")),
                None => (t("Connect drive"), t("The backup then continues by itself")),
            };
            return hero(Mood::Missing, WARN, head, if c.pending { waiting } else { f("By {0}", &[&next]) }, t("Other drive"), Act::Go(Page::Drive));
        }
        let unchanged = || t("Your existing backup is unchanged");
        match c.last_state {
            RunState::Full => return bad(WARN, t("Drive is full"), unchanged(), t("Try again"), Act::Run),
            RunState::Cancelled | RunState::Interrupted => {
                let head = if c.last_state == RunState::Interrupted { t("Interrupted") } else { t("Stopped") };
                return bad("media-playback-pause-symbolic", head, if c.manual { t("Not complete yet") } else { f("Continues {0}", &[&next]) }, t("Continue"), Act::Run);
            }
            RunState::Error => return bad(WARN, t("That did not work"), if c.manual { unchanged() } else { t("The app will try again shortly") }, t("Try again"), Act::Run),
            _ => {}
        }
        let unsaved: Vec<String> = folders.iter().filter(|x| s.saved_at(x).is_none() && !c.missing_folders.contains(&x.alias)).map(folder_name).collect();
        if !unsaved.is_empty() {
            let head = if unsaved.len() == folders.len() { t("Not backed up yet") } else { t("Not everything is backed up yet") };
            return bad(CLOCK, head, unsaved.join(", "), t("Back up now"), Act::Run);
        }
        if !c.missing_folders.is_empty() {
            let names: Vec<String> = c.missing_folders.iter().map(|a| self.name(a)).collect();
            return bad(WARN, f("{0} not found", &[&names.join(", ")]), t("The copy in the backup is kept"), t("Try again"), Act::Run);
        }
        if c.last_state == RunState::Hint {
            let head = if c.skipped_count == 1 { t("1 file skipped") } else { f("{0} files skipped", &[&c.skipped_count]) };
            return bad(WARN, head, self.skipped_text(&c), t("Try again"), Act::Run);
        }
        if let Some(last) = s.last_saved().filter(|_| c.manual) {
            return if self.calm() {
                hero(Mood::Good, CHECK, text::ago(last, now), text::cap(&text::when(last, now)), t("Back up now"), Act::Run)
            } else {
                bad(CLOCK, text::ago(last, now), t("Time for a new backup"), t("Back up now"), Act::Run)
            };
        }
        if self.st.borrow().autostart_off {
            return bad(WARN, t("Startup is off"), t("Nothing is backed up after a restart"), t("Turn on"), Act::Autostart);
        }
        hero(Mood::Good, CHECK, t("Everything is backed up"), text::cap(&text::when(s.last_saved().unwrap_or(now), now)), t("Back up now"), Act::Run)
    }

    fn skipped_text(&self, c: &AppConfig) -> String {
        let [file] = c.skipped_files.as_slice() else { return t("They will be included next time") };
        let name = file.rsplit('/').next().unwrap_or(file);
        let log = self.s.log();
        match log.first().and_then(|l| l.items.iter().find(|i| i.op == Op::Skipped && *file == format!("{}/{}", i.folder, i.file))) {
            Some(i) => format!("{name}: {}", text::reason(i.reason)),
            None => name.to_string(),
        }
    }

    pub fn run_text(&self) -> String {
        match self.s.progress() {
            Some(p) if p.checking => t("Checking older copies"),
            Some(p) if !p.comparing && p.total == 0 => t("Almost finished"),
            Some(p) if !p.comparing => f("{0} of {1}{2}", &[&number(p.done), &text::files(p.total), &self.time_left(p.fraction)]),
            _ => t("Looking for changes"),
        }
    }

    /// An estimate once there is enough to go by. It only changes in whole steps, so it does not flicker.
    fn time_left(&self, fraction: f64) -> String {
        let mut st = self.st.borrow_mut();
        let Some(passed) = st.copy_start.map(|c| c.elapsed().as_secs_f64()).filter(|p| *p >= 6.0 && fraction >= 0.02) else { return String::new() };
        let minutes = passed / 60.0 * (1.0 - fraction) / fraction;
        if st.shown_minutes == 0.0 || (minutes - st.shown_minutes).abs() > 0.7 {
            st.shown_minutes = minutes;
        }
        match st.shown_minutes {
            m if m < 1.0 => t(", less than 1 minute left"),
            m if m < 1.5 => t(", about 1 minute left"),
            m if m < 90.0 => f(", about {0} minutes left", &[&(m.round() as usize)]),
            m => f(", about {0} hours left", &[&((m / 60.0).round() as usize)]),
        }
    }

    pub fn note_progress(&self) {
        let copying = self.s.progress().is_some_and(|p| !p.comparing);
        let mut st = self.st.borrow_mut();
        if !copying {
            (st.copy_start, st.shown_minutes) = (None, 0.0);
        } else if st.copy_start.is_none() {
            st.copy_start = Some(Instant::now());
        }
    }

    pub fn drive_text(&self) -> String {
        if !self.st.borrow().looked {
            return t("One moment");
        }
        match self.s.target_drive() {
            Some(d) => f("{0} free", &[&text::size(d.free)]),
            None if self.s.empty_drive().is_some() => t("No backup"),
            None if self.s.net_target().is_some() => t("Not reachable"),
            None => t("Not connected"),
        }
    }
    pub fn drive_icon(&self) -> Icon {
        if self.s.net_target().is_some() { Icon::Nas } else { self.s.target_drive().map_or(Icon::Drive, |d| icon_of(d.kind)) }
    }
    pub fn drive_mood(&self) -> Mood {
        match () {
            _ if !self.st.borrow().looked => Mood::Good,
            _ if self.s.empty_drive().is_some() => Mood::Bad,
            _ if self.s.running() => Mood::Working,
            _ if self.s.target_drive().is_none() => if self.calm() { Mood::Away } else { Mood::Missing },
            _ => Mood::Good,
        }
    }
    pub fn next_text(&self) -> (String, String) {
        let c = self.s.config();
        match c.next_due.filter(|_| !c.manual) {
            Some(n) => (text::cap(&text::when(n, self.s.now())), t("Next backup")),
            None => (t("Only by hand"), t("Automatic backup is off")),
        }
    }

    // ---- Folders

    pub fn folders(&self) -> Vec<FolderRef> {
        if self.in_setup() { self.st.borrow().setup_folders.clone() } else { self.s.config().folders.clone() }
    }
    /// Known folders are shown in the current language, whatever they were called when the backup began.
    pub fn name(&self, alias: &str) -> String {
        self.folders().iter().find(|x| backup_core::set::same_name(&x.alias, alias)).map(folder_name).unwrap_or_else(|| alias.into())
    }

    pub fn tiles(&self) -> Vec<FolderTile> {
        let active: Vec<FolderRef> = self.folders().into_iter().filter(|x| x.active).collect();
        let mut list: Vec<FolderTile> = known::ALL.iter().map(|k| self.tile(active.iter().find(|x| x.known.as_deref() == Some(k)), Some(k))).collect();
        list.extend(active.iter().filter(|x| x.known.is_none()).map(|x| self.tile(Some(x), None)));
        list
    }
    fn tile(&self, x: Option<&FolderRef>, kind: Option<&'static str>) -> FolderTile {
        let path = kind.map(|k| self.s.pc().known_path(k)).or(x.and_then(|x| x.path.as_ref().map(PathBuf::from))).unwrap_or_default();
        let app = !self.in_setup();
        let missing = x.is_some_and(|x| app && self.s.config().missing_folders.contains(&x.alias));
        let unsaved = x.is_some_and(|x| app && self.s.saved_at(x).is_none());
        let info = if missing {
            t("Not found")
        } else if unsaved {
            t("Not backed up yet")
        } else {
            match self.st.borrow().stats.get(&path) {
                Some(Some((0, _))) => t("Empty"),
                Some(Some((_, size))) => text::size(*size),
                _ => t("Counting"),
            }
        };
        FolderTile { name: x.map(folder_name).unwrap_or_else(|| known::default_alias(kind.unwrap_or_default())), info, known: kind, alias: x.map(|x| x.alias.clone()), warn: missing || unsaved, path }
    }

    pub fn layers(&self) -> Vec<Layer> {
        let mut all: Vec<FolderRef> = self.folders().into_iter().filter(|x| x.active).collect();
        // "Everything else" lies at the bottom.
        all.sort_by_key(|x| if x.is_rest() { 0 } else { 1 + known::ALL.iter().position(|k| x.known.as_deref() == Some(k)).unwrap_or(99) });
        all.iter().map(|x| Layer { id: x.alias.clone(), look: look(x.known.as_deref()) }).collect()
    }

    /// Size of all chosen folders, or None while they are being counted.
    pub fn need(&self) -> Option<u64> {
        let st = self.st.borrow();
        let folders = if !self.s.config().setup_done { st.setup_folders.clone() } else { self.s.config().folders.clone() };
        folders.iter().filter(|x| x.active).map(|x| x.resolve(&**self.s.pc()).and_then(|p| st.stats.get(&p).copied().flatten()).map(|s| s.1)).sum()
    }
    pub fn total_text(&self) -> String {
        self.need().map(text::size).unwrap_or_else(|| t("Counting"))
    }

    pub fn measure_folders(self: &Rc<Self>) {
        let ui = self.clone();
        super::widgets::spawn(async move {
            let active: Vec<FolderRef> = ui.folders().into_iter().filter(|x| x.active).collect();
            let known = known::ALL.iter().map(|k| FolderRef { known: Some(k.to_string()), active: true, ..Default::default() });
            for x in known.chain(active.iter().filter(|x| x.known.is_none()).cloned()) {
                let (pc, all) = (ui.s.pc().clone(), active.clone());
                let Some(path) = x.resolve(&*pc) else { continue };
                let r = gtk::gio::spawn_blocking(move || {
                    let r = scan_source(&x, &*pc, &all, &std::sync::Arc::new(false.into()));
                    (r.files.len(), r.size())
                })
                .await;
                if let Ok(r) = r {
                    ui.st.borrow_mut().stats.insert(path, Some(r));
                    ui.refresh();
                }
            }
        });
    }

    // ---- Drives

    pub fn drive_problem(&self, d: &DriveEntry) -> Option<(String, Pick)> {
        let active: Vec<FolderRef> = self.folders().into_iter().filter(|x| x.active).collect();
        let nothing = |s: String| Some((s, Pick::Nothing));
        match self.s.check_drive(d, &active) {
            Some(DriveBlock::HoldsSource(a)) => return nothing(f("Holds your folder {0}", &[&self.name(&a)])),
            Some(DriveBlock::SameDisk) => return nothing(t("Same physical disk as your files")),
            Some(DriveBlock::ReadOnly) => return nothing(t("Read-only")),
            // A new drive for Linux belongs to the administrator. That can be changed.
            Some(DriveBlock::Denied) if d.kind != DriveKind::Network && !d.root.join("Backup").exists() => return Some((t("Unlock"), Pick::Unlock(d.root.clone()))),
            Some(DriveBlock::Denied) => return nothing(t("No permission to write")),
            None => {}
        }
        let mine = self.s.target_drive().is_some_and(|x| x.root == d.root);
        if !mine && self.need().is_some_and(|n| n > d.free) { nothing(t("Too small")) } else { None }
    }

    /// The drive picked in the setup, or the most suitable one.
    pub fn setup_drive(&self) -> Option<DriveEntry> {
        let ok: Vec<DriveEntry> = self.s.drives().into_iter().filter(|d| self.drive_problem(d).is_none()).collect();
        let picked = self.st.borrow().setup_drive.clone();
        let best = |d: &DriveEntry| match d.kind {
            DriveKind::External => 0,
            DriveKind::Internal => 1,
            DriveKind::UsbStick => 2,
            DriveKind::Network => 3,
        };
        ok.iter().find(|d| Some(&d.id) == picked.as_ref()).or_else(|| ok.iter().min_by_key(|d| best(d))).cloned()
    }

    pub fn drive_cards(&self) -> Vec<DriveCard> {
        let setup = self.in_setup();
        let chosen = if setup { self.setup_drive() } else { self.s.target_drive() }.map(|d| d.root);
        let can = self.can_change();
        let system = self.s.pc().disks_of(std::path::Path::new("/"));
        let mut drives = self.s.drives();
        drives.sort_by_key(|d| d.kind);
        let mut cards: Vec<DriveCard> = drives
            .iter()
            .filter(|d| chosen.as_ref() == Some(&d.root) || d.disks.is_empty() || !d.disks.iter().any(|x| system.contains(x)))
            .map(|d| {
                let on = chosen.as_ref() == Some(&d.root);
                let problem = if on { None } else { self.drive_problem(d) };
                let (note, tone, pick) = match problem {
                    None => (f("{0} free", &[&text::size(d.free)]), "", Pick::Drive(d.id.clone())),
                    Some((n, p)) => (n, if matches!(p, Pick::Unlock(_)) { "accent" } else { "" }, p),
                };
                DriveCard { name: display_name(d), kind: kind_name(d.kind), note, tone, on, enabled: on || can && pick != Pick::Nothing, icon: icon_of(d.kind), pick }
            })
            .collect();
        let far = self.s.net_target();
        if !setup && !self.s.has_target() && self.s.empty_drive().is_none() {
            let kind = if far.is_some() { t("Network drive") } else { t("Backup drive") };
            let (icon, pick) = if far.is_some() { (Icon::Nas, Pick::Reconnect) } else { (Icon::Drive, Pick::Nothing) };
            cards.insert(0, DriveCard { name: self.s.config().drive_name.clone(), kind, note: self.drive_text(), tone: "warning", on: true, enabled: true, icon, pick });
        }
        let st = self.st.borrow();
        let connecting = |name: &String| st.connecting.as_ref() == Some(name);
        for (name, usb) in &st.volumes {
            let note = if connecting(name) { t("Connecting…") } else { t("Mount") };
            let kind = if *usb { DriveKind::External } else { DriveKind::Internal };
            cards.push(DriveCard { name: name.clone(), kind: kind_name(kind), note, tone: "accent", on: false, enabled: can && st.connecting.is_none(), icon: icon_of(kind), pick: Pick::Volume(name.clone()) });
        }
        for d in &st.devices {
            if drives.iter().any(|x| x.label.ends_with(&format!("({})", d.name))) || !setup && far.as_ref().is_some_and(|x| x.name == d.name) {
                continue;
            }
            let note = if connecting(&d.name) { t("Connecting…") } else { t("Sign in") };
            cards.push(DriveCard { name: d.name.clone(), kind: t("Network drive"), note, tone: "accent", on: false, enabled: can && st.connecting.is_none(), icon: Icon::Nas, pick: Pick::Device(d.clone()) });
        }
        cards
    }

    // ---- History

    pub fn span(&self, l: &LogEntry) -> String {
        let now = self.s.now();
        if l.runs == 1 {
            text::cap(&text::short(l.at, now))
        } else if day(l.from) == day(l.at) {
            f("{0} to {1}", &[&text::cap(&text::short(l.from, now)), &text::time(l.at)])
        } else {
            f("{0} to {1}", &[&text::day_of(l.from, now), &text::day_of(l.at, now)])
        }
    }

    /// For every day the runs that touched it, newest first.
    pub fn runs_by_day(&self) -> HashMap<NaiveDate, Vec<LogEntry>> {
        let mut days: HashMap<NaiveDate, Vec<LogEntry>> = HashMap::new();
        for l in self.s.log().iter() {
            let mut d = day(l.at);
            // The details are not needed here.
            let short = LogEntry { items: l.items.iter().take(1).cloned().collect(), ..l.clone() };
            while d >= day(l.from) {
                days.entry(d).or_default().push(short.clone());
                d -= Duration::days(1);
            }
        }
        days
    }

    pub fn day_name(&self, d: NaiveDate) -> String {
        if d == day(self.s.now()) {
            return text::cap(&t("today"));
        }
        gtk::glib::DateTime::from_local(d.year(), d.month() as i32, d.day() as i32, 12, 0, 0.0).and_then(|x| x.format("%x")).map(|s| s.to_string()).unwrap_or_default()
    }

    /// Days in a row with a backup, or days since the last one.
    pub fn streak(&self) -> (usize, bool) {
        let days: Vec<NaiveDate> = self.runs_by_day().into_iter().filter(|x| x.1.iter().any(saved)).map(|x| x.0).collect();
        let Some(last) = days.iter().max() else { return (0, true) };
        let today = day(self.s.now());
        let start = if days.contains(&today) { today } else { today - Duration::days(1) };
        let n = (0..).take_while(|i| days.contains(&(start - Duration::days(*i)))).count();
        if n > 0 { (n, true) } else { ((today - *last).num_days().max(0) as usize, false) }
    }

    pub fn log_text(&self) -> (String, String) {
        let (n, good) = self.streak();
        (text::days(n), if good { t("backed up in a row") } else if self.s.config().manual { t("since the last backup") } else { t("without a backup") })
    }

    pub fn entry_head(&self, l: &LogEntry) -> (String, String) {
        let fine = saved(l) && l.outcome != Outcome::Hint;
        match touched(l) {
            0 => (if fine { t("Nothing new") } else { t("Note") }, if fine { t("Everything was already backed up") } else { summary(l) }),
            1 => (number(1), f("file on {0}", &[&l.drive])),
            n => (number(n), f("files on {0}", &[&l.drive])),
        }
    }

    pub fn entry_text(&self, l: &LogEntry) -> String {
        let names: Vec<String> = l.missing_folders.iter().map(|a| self.name(a)).collect();
        let why = if !names.is_empty() {
            Some(f("{0} not found", &[&names.join(", ")]))
        } else if l.outcome == Outcome::Full {
            Some(f("{0} needed, {1} free", &[&text::size(l.bytes_needed), &text::size(l.bytes_free)]))
        } else {
            l.error.clone()
        };
        match why {
            Some(w) => format!("{}: {w}", summary(l)),
            None => summary(l),
        }
    }
}

pub fn folder_name(x: &FolderRef) -> String {
    x.known.as_deref().and_then(known_kind).map(known::default_alias).unwrap_or_else(|| x.alias.clone())
}

pub fn kind_name(k: DriveKind) -> String {
    match k {
        DriveKind::Internal => t("Internal drive"),
        DriveKind::External => t("External drive"),
        DriveKind::UsbStick => t("USB stick"),
        DriveKind::Network => t("Network drive"),
    }
}
pub fn icon_of(k: DriveKind) -> Icon {
    match k {
        DriveKind::UsbStick => Icon::Stick,
        DriveKind::Network => Icon::Nas,
        _ => Icon::Drive,
    }
}

/// Sunday or Monday (0 or 1), by the region of the user.
pub fn first_weekday() -> u32 {
    let region = std::env::var("LC_ALL").ok().filter(|v| !v.is_empty()).or_else(|| std::env::var("LC_TIME").ok()).filter(|v| !v.is_empty()).or_else(|| std::env::var("LANG").ok()).unwrap_or_default();
    let country = region.split(['.', '@']).next().unwrap_or_default().split('_').nth(1).unwrap_or_default().to_string();
    if ["US", "CA", "BR", "MX", "AU", "JP", "KR", "IN", "ZA", "IL", "PH", "TW", "HK", "CO", "PE", "VE"].contains(&country.as_str()) { 0 } else { 1 }
}
