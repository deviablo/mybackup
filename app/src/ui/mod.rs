//! The window. This file holds its state and what happens on a click; `model` says what is shown, `pages` shows it.

pub mod model;
mod pages;
mod rows;
pub mod widgets;

use crate::l10n::{f, t};
use crate::net::{self, Login, NetDevice, NetError, Network, PlaceResult};
use crate::{autostart, text, update};
use adw::prelude::*;
use backup_core::models::*;
use backup_core::paths::{normalize, DriveEntry};
use backup_core::restore::{ConflictMode, RestoreItem, RestoreResult};
use backup_core::scan::ScanResult;
use backup_core::service::{display_name, BackupService, FolderBlock};
use backup_core::set::{keep_deleted, same_name, BackupSet, DeletedFile};
use gtk::{gio, glib};
use model::{Act, Pick};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use widgets::spawn;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page { Home, Restore, Log, Folders, Drive }

#[derive(Default)]
pub struct St {
    // Setup
    pub setup_folders: Vec<FolderRef>,
    pub drive_step: bool,
    pub skip_found: bool,
    pub step_since: Option<Instant>,
    pub setup_drive: Option<String>,
    pub setup_hour: u32,
    pub setup_manual: bool,
    pub foreign: Vec<BackupSet>,
    pub foreign_pick: usize,
    pub foreign_sizes: HashMap<PathBuf, u64>,
    pub recovery: Option<RestoreResult>,
    // Overview
    /// The drives were looked at since the start. Before that, nothing can be said about them.
    pub looked: bool,
    pub stats: HashMap<PathBuf, Option<(usize, u64)>>,
    pub autostart_off: bool,
    pub copy_start: Option<Instant>,
    pub shown_minutes: f64,
    // Drives
    pub devices: Vec<NetDevice>,
    /// Connected but not mounted: name and whether it is on the USB bus.
    pub volumes: Vec<(String, bool)>,
    pub seeking: bool,
    pub connecting: Option<String>,
    pub sizes: Option<(u64, u64, u64)>,
    pub measuring: bool,
    // Restore
    pub index: Option<HashMap<String, ScanResult>>,
    pub deleted: Vec<DeletedFile>,
    pub loading: bool,
    pub alias: Option<String>,
    pub dir: String,
    pub query: String,
    pub show_deleted: bool,
}

pub struct Ui {
    pub window: adw::ApplicationWindow,
    pub s: Rc<BackupService>,
    net: Arc<dyn Network>,
    demo: bool,
    toasts: adw::ToastOverlay,
    nav: adw::NavigationView,
    pub st: RefCell<St>,
    pages: pages::Pages,
    refreshing: Cell<bool>,
    kept: RefCell<Vec<Box<dyn std::any::Any>>>,
}

/// A question to the user. `extra` is shown below the text, `ready` says whether the main button can be used yet.
#[derive(Default)]
pub struct Ask {
    pub title: String,
    pub text: String,
    pub ok: String,
    /// Something is lost for good: red button, and Enter does not trigger it.
    pub danger: bool,
    /// Only a message, so there is nothing to cancel.
    pub info: bool,
    pub extra: Option<gtk::Widget>,
    pub focus: Option<gtk::Widget>,
    pub ready: Option<Rc<Cell<bool>>>,
    /// Calls the function whenever `ready` may have changed.
    pub watch: Option<Box<dyn FnOnce(Rc<dyn Fn()>)>>,
}

impl Ui {
    pub fn new(app: &adw::Application, s: Rc<BackupService>, net: Arc<dyn Network>, demo: bool) -> Rc<Self> {
        let mut folders = s.config().folders.clone();
        if folders.is_empty() {
            // Folders that do not exist would only lead to a warning every day.
            for k in known::ALL {
                if s.pc().known_path(k).is_dir() {
                    s.add_folder(&mut folders, Some(k), None);
                }
            }
        }
        let ui = Rc::new_cyclic(|weak| {
            let pages = pages::Pages::new(weak);
            let nav = adw::NavigationView::new();
            nav.set_pop_on_escape(true);
            let toasts = adw::ToastOverlay::new();
            toasts.set_child(Some(&nav));
            let window = adw::ApplicationWindow::builder().application(app).title(t("My Backup")).default_width(980).default_height(680).width_request(360).height_request(420).content(&toasts).icon_name(crate::APP_ID).build();
            let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 780sp").unwrap());
            pages.narrow(&narrow);
            window.add_breakpoint(narrow);
            let st = St { setup_folders: folders, setup_hour: 20, ..Default::default() };
            Self { window, s, net, demo, toasts, nav, st: RefCell::new(st), pages, refreshing: Cell::new(false), kept: Default::default() }
        });
        ui.show_root();
        let weak = Rc::downgrade(&ui);
        ui.s.on_changed(move || {
            if let Some(ui) = weak.upgrade() {
                ui.forget_files();
                ui.refresh();
            }
        });
        let weak = Rc::downgrade(&ui);
        ui.s.on_progress(move || {
            if let Some(ui) = weak.upgrade() {
                ui.note_progress();
                ui.pages.progress(&ui);
            }
        });
        let weak = Rc::downgrade(&ui);
        ui.nav.connect_visible_page_notify(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.refresh();
            }
        });
        let dark = {
            let w = ui.window.clone();
            move |m: &adw::StyleManager| if m.is_dark() { w.add_css_class("dark") } else { w.remove_css_class("dark") }
        };
        dark(&app.style_manager());
        app.style_manager().connect_dark_notify(dark);
        ui
    }

    /// Keeps something alive as long as the window.
    pub fn keep(&self, x: Box<dyn std::any::Any>) {
        self.kept.borrow_mut().push(x);
    }

    pub async fn start(self: &Rc<Self>) {
        self.check_autostart();
        self.look_for_volumes();
        self.s.refresh().await;
        self.st.borrow_mut().looked = true;
        self.refresh();
        if self.s.config().recovering {
            let ui = self.clone();
            spawn(async move { ui.recover().await });
            return;
        }
        if self.in_setup() {
            self.find_foreign().await;
        }
        self.measure_folders();
    }

    /// The window becomes visible: drives and files may have changed meanwhile.
    pub fn show(self: &Rc<Self>) {
        self.window.present();
        if !self.can_change() || !self.st.borrow().looked {
            return;
        }
        self.check_autostart();
        let ui = self.clone();
        spawn(async move { ui.s.refresh().await });
    }

    fn check_autostart(&self) {
        if !self.demo && self.s.config().setup_done {
            let off = !autostart::enable(false);
            self.st.borrow_mut().autostart_off = off;
        }
    }

    pub async fn drives_changed(self: &Rc<Self>) {
        self.look_for_volumes();
        self.s.tick(true).await;
        let recovering = self.s.config().recovering;
        if recovering && !self.s.busy() && self.s.has_target() {
            self.recover().await;
        } else if self.in_setup() && !recovering {
            self.find_foreign().await;
        }
    }

    pub fn in_setup(&self) -> bool {
        !self.s.config().setup_done
    }
    pub fn can_change(&self) -> bool {
        !self.s.running() && !self.s.busy()
    }

    /// Shows the current state, once per round no matter how often it is called.
    pub fn refresh(self: &Rc<Self>) {
        if self.refreshing.replace(true) {
            return;
        }
        let ui = self.clone();
        // Before the next picture is drawn: on slow PCs the animation would otherwise leave no time for it.
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            ui.refreshing.set(false);
            ui.pages.update(&ui);
            glib::ControlFlow::Break
        });
    }

    fn show_root(self: &Rc<Self>) {
        let root = if self.in_setup() { &self.pages.setup.page } else { &self.pages.home.page };
        self.nav.replace(std::slice::from_ref(root));
        self.pages.update(self);
    }

    pub fn go(self: &Rc<Self>, p: Page) {
        if p == Page::Home {
            self.nav.pop_to_page(&self.pages.home.page);
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            (st.alias, st.dir, st.query, st.show_deleted) = (None, String::new(), String::new(), false);
        }
        self.pages.restore.clear_search();
        let page = self.pages.page(p);
        self.pages.update_one(self, p);
        self.nav.push(page);
        match p {
            Page::Restore => self.load_files(),
            Page::Folders => self.measure_folders(),
            Page::Drive => {
                self.measure_folders();
                self.measure_backup();
                self.seek();
                let ui = self.clone();
                spawn(async move { ui.find_foreign().await });
            }
            _ => {}
        }
    }
    fn visible(&self, p: Page) -> bool {
        self.nav.visible_page().as_ref() == Some(self.pages.page(p))
    }

    pub fn show_entry(self: &Rc<Self>, l: &LogEntry) {
        let full = self.s.log().iter().find(|x| x.id == l.id).cloned();
        if let Some(l) = full {
            self.nav.push(&pages::entry_page(self, &l));
        }
    }

    pub fn say(&self, text: &str) {
        let toast = adw::Toast::new(text);
        toast.set_use_markup(false);
        toast.set_timeout(4 + text.len() as u32 / 25);
        self.toasts.add_toast(toast);
    }

    // ---- Questions

    pub async fn ask(&self, a: Ask) -> bool {
        let d = adw::AlertDialog::new(Some(&a.title), Some(&a.text));
        if !a.info {
            d.add_response("cancel", &t("Cancel"));
        }
        d.add_response("ok", &a.ok);
        d.set_close_response("cancel");
        d.set_response_appearance("ok", if a.danger { adw::ResponseAppearance::Destructive } else if a.info { adw::ResponseAppearance::Default } else { adw::ResponseAppearance::Suggested });
        d.set_default_response(Some(if a.danger { "cancel" } else { "ok" }));
        d.set_extra_child(a.extra.as_ref());
        if let Some(ready) = a.ready {
            d.set_response_enabled("ok", ready.get());
            if let Some(watch) = a.watch {
                let d = d.downgrade();
                watch(Rc::new(move || {
                    if let Some(d) = d.upgrade() {
                        d.set_response_enabled("ok", ready.get())
                    }
                }));
            }
        }
        if let Some(f) = &a.focus {
            d.set_focus(Some(f));
        }
        d.choose_future(Some(&self.window)).await == "ok"
    }

    async fn ask_text(&self, title: String, text: String, ok: String) -> bool {
        self.ask(Ask { title, text, ok, ..Default::default() }).await
    }
    async fn tell(&self, title: String, text: String) {
        self.ask(Ask { title, text, ok: t("OK"), info: true, ..Default::default() }).await;
    }

    /// Lets the user pick one of several things. Returns its position.
    async fn choose(&self, title: String, text: String, ok: String, choices: &[(String, String)], first: Option<usize>) -> Option<usize> {
        let list = widgets::list();
        let picked = Rc::new(Cell::new(first));
        let (ready, changed): (Rc<Cell<bool>>, Rc<RefCell<Option<Rc<dyn Fn()>>>>) = (Rc::new(Cell::new(first.is_some())), Default::default());
        let mut group: Option<gtk::CheckButton> = None;
        for (i, (name, note)) in choices.iter().enumerate() {
            let c = gtk::CheckButton::builder().valign(gtk::Align::Center).active(first == Some(i)).build();
            c.set_group(group.as_ref());
            group.get_or_insert(c.clone());
            let (p, r, w) = (picked.clone(), ready.clone(), changed.clone());
            c.connect_toggled(move |c| {
                if c.is_active() {
                    p.set(Some(i));
                    r.set(true);
                    if let Some(f) = &*w.borrow() {
                        f()
                    }
                }
            });
            let row = adw::ActionRow::builder().use_markup(false).title(name).subtitle(note).activatable_widget(&c).build();
            row.add_prefix(&c);
            list.append(&row);
        }
        let w = changed.clone();
        let watch: Box<dyn FnOnce(Rc<dyn Fn()>)> = Box::new(move |f| drop(w.replace(Some(f))));
        let ok = self.ask(Ask { title, text, ok, extra: Some(list.upcast()), ready: Some(ready), watch: Some(watch), ..Default::default() }).await;
        picked.get().filter(|_| ok)
    }

    pub async fn confirm_quit(self: &Rc<Self>) -> bool {
        self.window.present();
        self.ask_text(t("Quit My Backup?"), t("Nothing is backed up until the next start."), t("Quit")).await
    }

    pub fn about(self: &Rc<Self>) {
        self.window.present();
        // Not the dialog of libadwaita: its texts are English on systems without its language files.
        let b = widgets::vbox(6);
        widgets::margins(&b, 24, 0);
        b.append(&gtk::Image::builder().icon_name(crate::APP_ID).pixel_size(96).build());
        for (text, class) in [(t("My Backup"), "title-1"), ("Deviablo".into(), "dim-label"), (f("Version {0}", &[&env!("CARGO_PKG_VERSION")]), "dim-label")] {
            b.append(&gtk::Label::builder().label(text).css_classes([class]).build());
        }
        let list = widgets::list();
        list.set_margin_top(18);
        for (text, url) in [(t("Visit website"), update::PROJECT), (t("Report a problem"), "https://github.com/deviablo/mybackup/issues")] {
            let row = adw::ActionRow::builder().title(text).activatable(true).build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let ui = Rc::downgrade(self);
            row.connect_activated(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.open_page(url);
                }
            });
            list.append(&row);
        }
        let row = adw::ActionRow::builder().title(t("Check for updates")).activatable(true).build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let ui = Rc::downgrade(self);
        row.connect_activated(move |_| {
            if let Some(ui) = ui.upgrade() {
                ui.look_for_updates();
            }
        });
        list.append(&row);
        b.append(&list);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
        view.set_content(Some(&b));
        adw::Dialog::builder().title(t("About My Backup")).content_width(360).child(&view).build().present(Some(&self.window));
    }

    /// In the browser. If that does not work, the address is there to type it in.
    fn open_page(self: &Rc<Self>, url: &'static str) {
        let ui = self.clone();
        spawn(async move {
            match gtk::UriLauncher::new(url).launch_future(Some(&ui.window)).await {
                Err(e) if !e.matches(gtk::DialogError::Dismissed) => ui.tell(t("The browser could not be opened"), url.into()).await,
                _ => {}
            }
        });
    }

    /// Says whether there is a newer version. Getting it is up to the user.
    fn look_for_updates(self: &Rc<Self>) {
        let heading = gtk::Label::builder().label(t("Looking for updates…")).css_classes(["title-3"]).wrap(true).justify(gtk::Justification::Center).build();
        let installed = f("Installed version: {0}", &[&update::VERSION]);
        let details = gtk::Label::builder().label(&installed).wrap(true).justify(gtk::Justification::Center).build();
        let b = widgets::vbox(6);
        widgets::margins(&b, 24, 0);
        b.append(&heading);
        b.append(&details);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
        view.set_content(Some(&b));
        let dialog = adw::Dialog::builder().title(t("Check for updates")).content_width(360).child(&view).build();
        let (ui, d) = (Rc::downgrade(self), dialog.downgrade());
        let github = widgets::button(&t("Open on GitHub"), &["pill", "suggested-action"], move || {
            if let Some(ui) = ui.upgrade() {
                ui.open_page(update::PROJECT);
            }
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        github.set_halign(gtk::Align::Center);
        github.set_margin_top(12);
        github.set_visible(false);
        b.append(&github);
        dialog.present(Some(&self.window));
        spawn(async move {
            match gio::spawn_blocking(update::look).await {
                Ok(Ok(None)) => heading.set_label(&t("My Backup is up to date")),
                Ok(Ok(Some(newest))) => {
                    heading.set_label(&t("Update available"));
                    details.set_label(&format!("{}\n{installed}", f("New version: {0}", &[&newest])));
                    github.set_visible(true);
                }
                _ => {
                    heading.set_label(&t("Could not check for updates"));
                    details.set_label(&t("Is this PC online?"));
                }
            }
        });
    }

    // ---- Overview

    pub fn run_now(self: &Rc<Self>) {
        if self.can_change() && !self.in_setup() {
            let ui = self.clone();
            spawn(async move { ui.s.run(Trigger::Manual).await });
        }
    }

    pub fn act(self: &Rc<Self>, a: Act) {
        match a {
            Act::Cancel => self.s.cancel(),
            Act::Run => self.run_now(),
            Act::Go(p) => self.go(p),
            Act::Autostart => {
                autostart::enable(true);
                self.st.borrow_mut().autostart_off = false;
                self.refresh();
            }
            Act::Renew => {
                let ui = self.clone();
                spawn(async move {
                    if let Some(d) = ui.s.empty_drive() {
                        ui.renew(&d).await
                    }
                });
            }
            Act::Explain => {
                let ui = self.clone();
                spawn(async move {
                    // Not inside the call: the settings must be free while the message is on screen.
                    let drive = ui.s.config().drive_name.clone();
                    match ui.s.net_target() {
                        Some(n) => ui.tell(f("{0} not reachable", &[&n.name]), t("Switch the device on and connect to your home network, then you can back up.")).await,
                        None => ui.tell(t("Connect drive"), f("Connect {0}, then you can back up.", &[&drive])).await,
                    }
                });
            }
        }
    }

    /// The backup is gone from its drive: start a new one there.
    async fn renew(self: &Rc<Self>, d: &DriveEntry) {
        let name = self.s.config().drive_name.clone();
        let text = f("A new backup is created on {0}. If the old one is in the trash, restore it there instead. The app then finds it by itself.", &[&name]);
        if self.ask_text(t("Back up again?"), text, t("Back up again")).await {
            self.switch_to(&d.id).await;
        }
    }

    async fn switch_to(self: &Rc<Self>, id: &str) {
        self.go(Page::Home);
        if let Err(e) = self.s.switch_drive(id).await {
            self.tell(t("That did not work"), e.to_string()).await;
        }
    }

    pub fn change_time(self: &Rc<Self>) {
        let ui = self.clone();
        spawn(async move {
            let (group, hint) = (adw::PreferencesGroup::new(), widgets::wrapped(&["dim-label"]));
            let c = pages::time_rows(&ui, &group, &hint);
            let b = widgets::vbox(14);
            b.append(&hint);
            b.append(&group);
            ui.ask(Ask { title: t("Automatic backup"), ok: t("Done"), info: true, extra: Some(b.upcast()), ..Default::default() }).await;
            drop(c);
        });
    }

    pub fn hour(&self) -> u32 {
        if self.in_setup() { self.st.borrow().setup_hour } else { self.s.config().hour }
    }
    pub fn set_hour(self: &Rc<Self>, h: u32) {
        if self.in_setup() {
            self.st.borrow_mut().setup_hour = h;
        } else if h != self.hour() {
            self.s.set_hour(h);
        }
        self.refresh();
    }
    pub fn automatic(&self) -> bool {
        if self.in_setup() { !self.st.borrow().setup_manual } else { !self.s.config().manual }
    }
    pub fn set_automatic(self: &Rc<Self>, on: bool) {
        if self.in_setup() {
            self.st.borrow_mut().setup_manual = !on;
        } else if on != self.automatic() {
            self.s.set_automatic(on);
        }
        self.refresh();
    }

    // ---- Setup

    pub fn step_recover(&self) -> bool {
        self.in_setup() && self.s.config().recovering
    }
    pub fn step_found(&self) -> bool {
        let st = self.st.borrow();
        self.in_setup() && !self.s.config().recovering && !st.skip_found && !st.foreign.is_empty()
    }

    pub fn setup_back(self: &Rc<Self>) {
        if self.step_recover() {
            let ui = self.clone();
            spawn(async move { ui.recover().await });
            return;
        }
        let found = self.step_found();
        {
            let mut st = self.st.borrow_mut();
            if found {
                (st.skip_found, st.drive_step, st.step_since) = (true, false, Some(Instant::now()));
            } else if st.drive_step {
                st.drive_step = false;
            } else {
                st.skip_found = false;
            }
        }
        self.refresh();
    }

    pub fn setup_next(self: &Rc<Self>) {
        let ui = self.clone();
        spawn(async move {
            if ui.step_recover() {
                let r = ui.st.borrow().recovery.clone();
                if !ui.s.finish_recovery(r.as_ref()).await {
                    ui.st.borrow_mut().recovery = Some(RestoreResult { backup_lost: true, ..Default::default() });
                    ui.refresh();
                    return;
                }
                let n = ui.s.target().map_or(0, |s| s.info.waiting.len());
                ui.entered(&if n > 0 { f("{0} stay in the backup until you restore them", &[&text::files(n)]) } else { String::new() });
                return;
            }
            if ui.step_found() {
                ui.adopt().await;
                return;
            }
            // Same button, same place: a double click on "Next" must not start the backup unseen.
            let quick = ui.st.borrow().step_since.is_some_and(|s| s.elapsed() < Duration::from_millis(800));
            if !ui.st.borrow().drive_step {
                {
                    let mut st = ui.st.borrow_mut();
                    (st.drive_step, st.step_since) = (true, Some(Instant::now()));
                }
                ui.refresh();
                ui.seek();
                return;
            }
            let Some(d) = ui.setup_drive().filter(|_| !quick) else { return };
            let (folders, hour, manual) = {
                let st = ui.st.borrow();
                (st.setup_folders.clone(), st.setup_hour, st.setup_manual)
            };
            let (u, entered) = (ui.clone(), Rc::new(Cell::new(false)));
            let e = entered.clone();
            ui.s.on_changed(move || {
                // The setup is over as soon as the first backup begins.
                if !u.in_setup() && !e.replace(true) {
                    u.entered("");
                }
            });
            if let Err(x) = ui.s.complete_setup(&d.id, hour, folders, manual).await {
                entered.set(true);
                ui.tell(t("That did not work"), x.to_string()).await;
            }
        });
    }

    fn entered(self: &Rc<Self>, message: &str) {
        self.check_autostart();
        self.show_root();
        if !message.is_empty() {
            self.say(message);
        }
    }

    pub async fn find_foreign(self: &Rc<Self>) {
        let all = self.s.find_foreign().await;
        {
            let mut st = self.st.borrow_mut();
            if all.is_empty() {
                st.skip_found = false;
            }
            st.foreign_pick = st.foreign_pick.min(all.len().saturating_sub(1));
            st.foreign = all.clone();
        }
        self.refresh();
        for x in all {
            if self.st.borrow().foreign_sizes.contains_key(&x.root) {
                continue;
            }
            let dir = x.files_dir();
            if let Ok(n) = gio::spawn_blocking(move || sum(&dir)).await {
                self.st.borrow_mut().foreign_sizes.insert(x.root, n);
                self.refresh();
            }
        }
    }

    /// Another PC wrote this backup not long ago and probably still does.
    pub fn in_use_elsewhere(&self, x: &BackupSet) -> bool {
        x.info.pc != self.s.pc().name() && x.info.last_completed.is_none_or(|l| self.s.now() - l <= keep_deleted())
    }

    async fn adopt(self: &Rc<Self>) {
        let Some(set) = ({
            let st = self.st.borrow();
            st.foreign.get(st.foreign_pick).cloned()
        }) else { return };
        let mut folders = self.s.map_folders(&set.info);
        let pc = set.info.pc.clone();
        if self.in_use_elsewhere(&set) {
            let text = f("It then continues the backup of {0}. If {1} still backs up itself, choose “Start new”.", &[&pc, &pc]);
            if !self.ask_text(f("Does this PC replace {0}?", &[&pc]), text, t("Yes, replace")).await {
                return;
            }
        }
        for x in folders.iter_mut() {
            if !self.s.needs_place(x) {
                continue;
            }
            // The drive this folder lived on does not exist here.
            let old = x.path.clone().unwrap_or_default();
            let text = f("The previous location {0} does not exist on this PC. Choose a folder in which to create “{1}”.", &[&old, &x.alias]);
            if !self.ask_text(f("Where should “{0}” go?", &[&x.alias]), text, t("Choose folder")).await {
                return;
            }
            let Some(place) = self.pick_folder().await else { return };
            x.path = Some(place.join(&x.alias).to_string_lossy().into_owned());
        }
        self.s.adopt(&set, folders).await;
        self.recover().await;
    }

    async fn recover(self: &Rc<Self>) {
        self.st.borrow_mut().recovery = None;
        self.refresh();
        if !self.s.has_target() {
            self.s.refresh().await;
        }
        let r = self.s.recover().await;
        let (complete, n) = (r.complete(), r.restored);
        self.st.borrow_mut().recovery = Some(r);
        if complete {
            self.entered(&if n == 0 { t("Everything is already there") } else { f("{0} brought back", &[&text::files(n)]) });
            self.measure_folders();
            self.s.tick(false).await;
        } else {
            self.refresh();
        }
    }

    // ---- Folders

    fn change_folders<T>(&self, change: impl FnOnce(&mut Vec<FolderRef>) -> T) -> T {
        if !self.in_setup() {
            return self.s.edit_folders(change);
        }
        let mut all = self.st.borrow().setup_folders.clone();
        let r = change(&mut all);
        self.st.borrow_mut().setup_folders = all;
        r
    }

    fn folders_changed(self: &Rc<Self>, message: &str) {
        if !self.in_setup() {
            self.s.save();
            self.say(message);
        }
        self.measure_folders();
        self.refresh();
    }

    pub fn toggle_folder(self: &Rc<Self>, known: Option<&'static str>, alias: Option<String>) {
        let ui = self.clone();
        spawn(async move {
            if ui.s.busy() {
                return;
            }
            let Some(alias) = alias else {
                let added = ui.change_folders(|all| ui.s.add_folder(all, known, None));
                ui.folders_changed(&f("{0} is included from the next backup", &[&model::folder_name(&added)]));
                return;
            };
            let name = ui.name(&alias);
            let text = t("Your originals stay. The copies in the backup are deleted after 30 days.");
            if !ui.in_setup() && !ui.ask_text(f("Stop backing up {0}?", &[&name]), text, t("Remove")).await || ui.s.busy() {
                return;
            }
            ui.change_folders(|all| ui.s.deactivate(all, &alias));
            ui.folders_changed(&f("{0} is no longer backed up", &[&name]));
        });
    }

    async fn pick_folder(&self) -> Option<PathBuf> {
        let d = gtk::FileDialog::builder().title(t("Choose folder")).modal(true).initial_folder(&gio::File::for_path(self.s.pc().home())).build();
        d.select_folder_future(Some(&self.window)).await.ok()?.path()
    }

    pub fn add_folder(self: &Rc<Self>) {
        let ui = self.clone();
        spawn(async move {
            let Some(path) = ui.pick_folder().await.filter(|_| !ui.s.busy()) else { return };
            let kind = known::ALL.into_iter().find(|k| normalize(&ui.s.pc().known_path(k)) == normalize(&path));
            let target = ui.s.target().filter(|_| !ui.in_setup()).map(|x| x.drive_root);
            if let Some(b) = ui.s.check_folder(&path, &ui.folders(), target.as_deref()) {
                let why = match b {
                    FolderBlock::AlreadyIncluded(by) => f("It is already backed up with “{0}”.", &[&ui.name(&by)]),
                    FolderBlock::OnBackupDrive => t("It is on the backup drive. If the drive fails, both the original and the copy would be gone."),
                    FolderBlock::WholeDrive => t("Please choose a single folder instead of a whole drive."),
                    FolderBlock::System => t("This is a system folder. If the worst happens, you simply reinstall Linux and your programs."),
                    FolderBlock::OddName => t("Its name contains characters that cannot be read. Rename it and try again."),
                };
                ui.tell(t("This folder can’t be used"), why).await;
                return;
            }
            let added = ui.change_folders(|all| ui.s.add_folder(all, kind, if kind.is_none() { Some(&path) } else { None }));
            ui.folders_changed(&f("{0} is included from the next backup", &[&model::folder_name(&added)]));
        });
    }

    // ---- Drives

    fn volumes(&self) -> Vec<(gio::Volume, String, bool)> {
        if self.demo {
            return vec![];
        }
        let all = gio::VolumeMonitor::get().volumes().into_iter().filter(|v| v.can_mount() && v.get_mount().is_none() && v.identifier("class").as_deref() != Some("network") && v.identifier("unix-device").is_some());
        all.map(|v| (v.name().to_string(), v.drive().is_some_and(|d| d.is_removable()), v)).map(|(n, usb, v)| (v, n, usb)).collect()
    }
    /// Drives that are connected but not mounted. Linux often waits with that until somebody opens them.
    fn look_for_volumes(&self) {
        let v = self.volumes().into_iter().map(|(_, n, usb)| (n, usb)).collect();
        self.st.borrow_mut().volumes = v;
    }

    pub fn pick_drive(self: &Rc<Self>, p: Pick) {
        let ui = self.clone();
        spawn(async move {
            match p {
                Pick::Nothing => {}
                Pick::Drive(id) => {
                    if ui.in_setup() {
                        ui.st.borrow_mut().setup_drive = Some(id);
                        ui.refresh();
                    } else if let Some(d) = ui.s.drives().into_iter().find(|d| d.id == id).filter(|d| ui.s.target_drive().is_none_or(|x| x.id != d.id)) {
                        ui.switch(&d).await;
                    }
                }
                Pick::Unlock(root) => ui.unlock(&root).await,
                Pick::Device(d) => ui.connect(d, None).await,
                Pick::Reconnect => {
                    if let Some(n) = ui.s.net_target() {
                        let folder = net::parse_address(&glib::Uri::unescape_string(&n.root, None::<&str>).unwrap_or_default()).and_then(|x| x.1);
                        ui.connect(NetDevice { host: n.host, name: n.name }, folder).await;
                    }
                }
                Pick::Volume(name) => {
                    let Some((v, ..)) = ui.volumes().into_iter().find(|v| v.1 == name) else { return };
                    ui.st.borrow_mut().connecting = Some(name);
                    ui.refresh();
                    // Encrypted drives ask for their password in a dialog of the desktop.
                    let op = gtk::MountOperation::new(Some(&ui.window));
                    let r = v.mount_future(gio::MountMountFlags::NONE, Some(&op)).await;
                    ui.st.borrow_mut().connecting = None;
                    ui.drives_changed().await;
                    ui.refresh();
                    // Whoever closed the question for the password knows that already.
                    if r.is_err_and(|e| !e.matches(gio::IOErrorEnum::FailedHandled)) {
                        ui.say(&t("The drive could not be opened"));
                    }
                }
            }
        });
    }

    async fn switch(self: &Rc<Self>, d: &DriveEntry) {
        if self.s.empty_drive().is_some_and(|e| e.id == d.id) {
            self.renew(d).await;
            return;
        }
        let old = self.s.config().drive_name.clone();
        let text = f("The backup on {0} stays there but is no longer updated.", &[&old]);
        if self.ask_text(f("Switch to {0}?", &[&display_name(d)]), text, t("Switch")).await {
            self.switch_to(&d.id).await;
        }
    }

    /// A freshly formatted drive for Linux belongs to the administrator. This creates a folder on it that the user may write to.
    async fn unlock(self: &Rc<Self>, root: &Path) {
        let text = t("It still belongs to the administrator. The app creates the folder “Backup” on it for you. Linux asks for your password to do this.");
        if !self.ask_text(t("Unlock drive?"), text, t("Unlock")).await {
            return;
        }
        let target = root.join(backup_core::set::CONTAINER);
        let ok = gio::spawn_blocking(move || {
            let (user, group) = (rustix::process::getuid().as_raw(), rustix::process::getgid().as_raw());
            // An existing folder belongs to somebody else and stays that way.
            !backup_core::copy::exists(&target)
                && std::process::Command::new("pkexec").args(["/usr/bin/install", "-d", "-m", "0755", "-o", &user.to_string(), "-g", &group.to_string(), "--"]).arg(&target).status().is_ok_and(|s| s.success())
        })
        .await
        .unwrap_or(false);
        self.s.refresh().await;
        self.refresh();
        if !ok {
            self.say(&t("The drive was not unlocked"));
        }
    }

    pub fn seek(self: &Rc<Self>) {
        {
            let mut st = self.st.borrow_mut();
            if st.seeking {
                return;
            }
            st.seeking = true;
            st.devices.clear();
        }
        self.refresh();
        let (tx, rx) = std::sync::mpsc::channel();
        let net = self.net.clone();
        let work = gio::spawn_blocking(move || net.discover(&|d| drop(tx.send(d))));
        let ui = self.clone();
        let done = Rc::new(Cell::new(false));
        let d = done.clone();
        let take = move |ui: &Rc<Ui>| {
            let mut any = false;
            while let Ok(d) = rx.try_recv() {
                let mut st = ui.st.borrow_mut();
                if st.devices.iter().all(|x| x.name != d.name) {
                    st.devices.push(d);
                    any = true;
                }
            }
            if any {
                ui.refresh();
            }
        };
        glib::timeout_add_local(Duration::from_millis(200), move || {
            take(&ui);
            if !d.get() {
                return glib::ControlFlow::Continue;
            }
            ui.st.borrow_mut().seeking = false;
            ui.refresh();
            glib::ControlFlow::Break
        });
        spawn(async move {
            let _ = work.await;
            done.set(true);
        });
    }

    /// For a device the search did not find.
    pub fn add_by_address(self: &Rc<Self>) {
        let ui = self.clone();
        spawn(async move {
            let entry = adw::EntryRow::builder().title(t("Address, for example smb://device/folder")).activates_default(true).build();
            entry.set_tooltip_text(Some(&t("The file manager shows the name under “Network”. You also find it in the settings of your device.")));
            let list = widgets::list();
            list.append(&entry);
            let ready = Rc::new(Cell::new(false));
            let (e, r) = (entry.clone(), ready.clone());
            let watch: Box<dyn FnOnce(Rc<dyn Fn()>)> = Box::new(move |f| {
                e.connect_changed(move |e| {
                    r.set(net::parse_address(&e.text()).is_some());
                    f();
                });
            });
            let ask = Ask {
                title: t("Not listed?"), text: t("Hard drive or USB stick: just plug it in and it appears by itself. For a network drive, enter the address here."),
                ok: t("Next"), extra: Some(list.upcast()), focus: Some(entry.clone().upcast()), ready: Some(ready), watch: Some(watch), ..Default::default()
            };
            if ui.ask(ask).await {
                if let Some((host, folder)) = net::parse_address(&entry.text()) {
                    ui.connect(NetDevice { name: host.clone(), host }, folder).await;
                }
            }
        });
    }

    async fn connect(self: &Rc<Self>, device: NetDevice, folder: Option<String>) {
        if self.st.borrow().connecting.is_some() {
            return;
        }
        self.st.borrow_mut().connecting = Some(device.name.clone());
        self.refresh();
        if let Some(id) = self.place(&device, folder).await {
            self.s.add_place(NetPlace { root: id.clone(), name: device.name.clone(), host: device.host.clone() }).await;
            match self.s.drives().into_iter().find(|d| d.id == id) {
                None => self.not_there(&device.name).await,
                Some(d) if !self.in_setup() => {
                    if self.s.target_drive().is_none_or(|x| x.id != id) {
                        self.switch(&d).await;
                    }
                }
                Some(d) => {
                    self.st.borrow_mut().setup_drive = Some(id);
                    self.find_foreign().await;
                    // There is a backup already, maybe the one this PC had before.
                    let mut st = self.st.borrow_mut();
                    if let Some(i) = st.foreign.iter().position(|x| x.drive_root == d.root) {
                        (st.foreign_pick, st.skip_found) = (i, false);
                    }
                }
            }
        }
        self.st.borrow_mut().connecting = None;
        self.refresh();
    }

    async fn not_there(&self, name: &str) {
        self.tell(f("{0} not reachable", &[&name]), t("Is the device switched on and on the same network?")).await;
    }

    /// Leads to a folder that a backup can really use, or None if the user gave up. Returns its address.
    async fn place(self: &Rc<Self>, device: &NetDevice, folder: Option<String>) -> Option<String> {
        let (net, host) = (self.net.clone(), device.host.clone());
        let there = {
            let (net, host) = (net.clone(), host.clone());
            gio::spawn_blocking(move || net.is_there(&host)).await.unwrap_or(false)
        };
        if !there {
            self.not_there(&device.name).await;
            return None;
        }
        // The desktop may know the login already, so ask only when it is needed.
        let mut login: Option<Login> = None;
        let mut folder = folder;
        loop {
            let (n, h, l, x) = (net.clone(), host.clone(), login.clone(), folder.clone());
            let result = gio::spawn_blocking(move || match x {
                Some(x) => n.open(&h, &x, l).map(|d| (vec![], Some(d))),
                None => n.folders(&h, l).map(|f| (f, None)),
            })
            .await
            .unwrap_or(Err(NetError::Unreachable));
            let user = login.as_ref().map(|l| l.user.clone()).unwrap_or_default();
            match result {
                Ok((_, Some(d))) => return self.check_place(device, d).await,
                Ok((names, None)) if names.is_empty() => {
                    self.tell(t("No folder found"), f("Share a folder on {0} that {1} may write to.", &[&device.name, &user])).await;
                    return None;
                }
                Ok((names, None)) => {
                    let i = if names.len() == 1 {
                        0
                    } else {
                        let c: Vec<(String, String)> = names.iter().map(|n| (n.clone(), String::new())).collect();
                        self.choose(t("Which folder?"), t("This PC gets its own folder inside."), t("Next"), &c, None).await?
                    };
                    folder = Some(names[i].clone());
                }
                Err(NetError::Denied) => {
                    let error = if login.is_some() { t("User or password is wrong") } else { String::new() };
                    login = Some(self.sign_in(&device.name, &user, &error).await?);
                }
                Err(NetError::NotFound) => {
                    let x = folder.unwrap_or_default();
                    self.tell(t("No folder found"), f("There is no folder “{1}” on {0} that you may open.", &[&device.name, &x])).await;
                    return None;
                }
                Err(NetError::Unreachable) => {
                    self.not_there(&device.name).await;
                    return None;
                }
            }
        }
    }

    async fn sign_in(&self, device: &str, user: &str, error: &str) -> Option<Login> {
        let name = adw::EntryRow::builder().title(t("User")).text(user).activates_default(true).build();
        let password = adw::PasswordEntryRow::builder().title(t("Password")).activates_default(true).build();
        let list = widgets::list();
        list.append(&name);
        list.append(&password);
        let b = widgets::vbox(12);
        if !error.is_empty() {
            let l = widgets::wrapped(&["error"]);
            l.set_text(error);
            b.append(&l);
        }
        b.append(&list);
        let ready = Rc::new(Cell::new(!user.is_empty()));
        let (n, r) = (name.clone(), ready.clone());
        let watch: Box<dyn FnOnce(Rc<dyn Fn()>)> = Box::new(move |f| {
            n.connect_changed(move |n| {
                r.set(!n.text().trim().is_empty());
                f();
            });
        });
        let focus = if user.is_empty() { name.clone().upcast::<gtk::Widget>() } else { password.clone().upcast() };
        let ok = self
            .ask(Ask {
                title: f("Sign in to {0}", &[&device]), text: t("Your keyring remembers the sign-in. With a separate user for each person, your files stay private."),
                ok: t("Sign in"), extra: Some(b.upcast()), focus: Some(focus), ready: Some(ready), watch: Some(watch), ..Default::default()
            })
            .await;
        ok.then(|| Login { user: name.text().trim().to_string(), password: password.text().to_string() })
    }

    async fn check_place(&self, device: &NetDevice, d: DriveEntry) -> Option<String> {
        let (net, host, root) = (self.net.clone(), device.host.clone(), d.root.clone());
        let r = gio::spawn_blocking(move || net.try_out(&host, &root)).await.unwrap_or(PlaceResult::NotFound);
        let problem = match r {
            PlaceResult::Ok => return Some(d.id),
            PlaceResult::ReadOnly => f("You may not write to the folder “{0}”.", &[&d.label]),
            PlaceResult::NoDates => f("{0} does not remember when a file was changed. Without that, the app cannot detect changes.", &[&device.name]),
            PlaceResult::ThisPc => t("That is this PC. If it breaks, the original and the copy would both be gone."),
            PlaceResult::NotFound => t("Is the device switched on and on the same network?"),
        };
        self.tell(t("This folder can’t be used"), problem).await;
        None
    }

    pub fn measure_backup(self: &Rc<Self>) {
        let Some(set) = self.s.target().filter(|_| !self.s.running()) else { return };
        if std::mem::replace(&mut self.st.borrow_mut().measuring, true) {
            return;
        }
        let ui = self.clone();
        let drive = self.s.target_drive();
        spawn(async move {
            let r = gio::spawn_blocking(move || {
                let others = BackupSet::find_all(drive.as_slice()).into_iter().filter(|o| o.root != set.root).map(|o| sum(&o.root)).sum();
                (sum(&set.files_dir()), sum(&set.deleted_dir()), others)
            })
            .await;
            {
                let mut st = ui.st.borrow_mut();
                st.measuring = false;
                st.sizes = r.ok();
            }
            ui.refresh();
        });
    }

    pub fn fetch_foreign(self: &Rc<Self>, x: BackupSet) {
        let ui = self.clone();
        spawn(async move {
            let r = ui.s.fetch_foreign(&x).await;
            ui.say(&result_text(&r));
        });
    }

    pub fn delete_foreign(self: &Rc<Self>, x: BackupSet) {
        let ui = self.clone();
        spawn(async move {
            if !ui.ask(Ask { title: t("Delete older backup?"), text: t("The files in it will be gone for good."), ok: t("Delete"), danger: true, ..Default::default() }).await {
                return;
            }
            let ok = ui.s.delete(x.root).await;
            ui.find_foreign().await;
            ui.measure_backup();
            ui.say(&if ok { t("Deleted") } else { t("Some files could not be deleted") });
        });
    }

    // ---- Restore

    fn forget_files(self: &Rc<Self>) {
        if !self.can_change() {
            return;
        }
        self.st.borrow_mut().index = None;
        if self.visible(Page::Restore) {
            self.load_files();
        }
        if self.visible(Page::Drive) {
            self.measure_backup();
        }
    }

    pub fn load_files(self: &Rc<Self>) {
        let Some(set) = self.s.target() else { return };
        {
            let mut st = self.st.borrow_mut();
            if st.loading || st.index.is_some() {
                return;
            }
            st.loading = true;
        }
        self.refresh();
        let ui = self.clone();
        spawn(async move {
            let r = gio::spawn_blocking(move || {
                let no = Arc::new(false.into());
                let all: HashMap<String, ScanResult> = set.stored_aliases().into_iter().map(|a| (a.clone(), set.read(&set.files_dir().join(&a), &no))).collect();
                (all, set.deleted(&no))
            })
            .await
            .unwrap_or_default();
            {
                let mut st = ui.st.borrow_mut();
                (st.index, st.deleted, st.loading) = (Some(r.0), r.1, false);
            }
            ui.pages.restore.outdate();
            ui.refresh();
        });
    }

    pub fn open_folder(self: &Rc<Self>, alias: Option<String>, dir: String) {
        {
            let mut st = self.st.borrow_mut();
            (st.alias, st.dir, st.query) = (alias, dir, String::new());
        }
        self.pages.restore.clear_search();
        self.pages.restore.outdate();
        self.refresh();
    }
    pub fn folder_up(self: &Rc<Self>) {
        let (alias, dir) = {
            let st = self.st.borrow();
            (st.alias.clone(), st.dir.clone())
        };
        match dir.rsplit_once('/') {
            Some((up, _)) => self.open_folder(alias, up.into()),
            None if !dir.is_empty() => self.open_folder(alias, String::new()),
            None => self.open_folder(None, String::new()),
        }
    }

    /// Files in the backup for folder, path and whether that is a folder.
    fn collect(&self, picks: &[(String, String, bool)]) -> Vec<RestoreItem> {
        let mut list = vec![];
        let (Some(set), st) = (self.s.target(), self.st.borrow()) else { return list };
        let Some(index) = &st.index else { return list };
        let folders = self.s.config().folders.clone();
        for (alias, rel, folder) in picks {
            let Some(root) = folders.iter().find(|x| same_name(&x.alias, alias)).and_then(|x| x.resolve(&**self.s.pc())) else { continue };
            let Some(files) = index.get(alias).map(|i| &i.files) else { continue };
            let below = format!("{rel}/");
            for (r, m) in files.iter().filter(|(r, _)| if *folder { rel.is_empty() || r.starts_with(&below) } else { *r == rel }) {
                list.push(RestoreItem { alias: alias.clone(), rel: r.clone(), source: set.file_path(alias, r), target: root.join(r), meta: *m, deleted: None });
            }
        }
        list
    }

    pub fn restore_all(self: &Rc<Self>) {
        let all: Vec<_> = self.st.borrow().index.iter().flat_map(|i| i.keys()).map(|a| (a.clone(), String::new(), true)).collect();
        self.restore(self.collect(&all));
    }
    pub fn restore_picked(self: &Rc<Self>, picks: &[(String, String, bool)]) {
        self.restore(self.collect(picks));
    }
    pub fn restore_deleted(self: &Rc<Self>, d: &DeletedFile) {
        self.restore(self.s.item_of(d).into_iter().collect());
    }

    fn restore(self: &Rc<Self>, items: Vec<RestoreItem>) {
        let Some(set) = self.s.target().filter(|_| !items.is_empty() && self.can_change()) else { return };
        let ui = self.clone();
        spawn(async move {
            let folders = ui.s.config().folders.clone();
            let lost = folders.iter().filter(|x| items.iter().any(|i| same_name(&i.alias, &x.alias))).find(|x| ui.s.needs_place(&FolderRef { active: true, ..(*x).clone() }));
            if let Some(x) = lost {
                ui.tell(t("The original location is missing"), f("{0} is not available. Connect the drive and try again.", &[&x.path.clone().unwrap_or_default()])).await;
                return;
            }
            let (all, whole, conflicts) = match ui.s.complete(&set, items).await {
                Ok(x) => x,
                Err(e) => {
                    ui.say(&e.to_string());
                    return;
                }
            };
            if !whole.is_empty() {
                let names: Vec<String> = whole.iter().map(|a| ui.name(a)).collect();
                let text = f("{0} is missing on this PC and will be created again with {1}.", &[&names.join(", "), &text::files(all.len())]);
                if !ui.ask_text(t("Bring back the whole folder?"), text, t("Restore")).await {
                    return;
                }
            }
            let mut mode = ConflictMode::KeepBoth;
            if conflicts > 0 {
                let title = if conflicts == 1 { t("File already exists") } else { f("{0:N0} files already exist", &[&conflicts]) };
                let choices = [(t("Keep both"), String::new()), (t("Replace"), t("Newer changes will be lost"))];
                match ui.choose(title, t("There is a different version on this PC."), t("Restore"), &choices, Some(0)).await {
                    None => return,
                    Some(1) => mode = ConflictMode::Replace,
                    _ => {}
                }
            }
            let r = ui.s.restore(all, mode).await;
            ui.say(&result_text(&r));
        });
    }

    pub fn delete_forever(self: &Rc<Self>) {
        let ui = self.clone();
        spawn(async move {
            let n = ui.st.borrow().deleted.len();
            let Some(set) = ui.s.target().filter(|_| n > 0 && ui.can_change()) else { return };
            if !ui.ask(Ask { title: f("Delete {0}?", &[&text::files(n)]), text: t("None of it can be restored after this."), ok: t("Delete"), danger: true, ..Default::default() }).await {
                return;
            }
            let ok = ui.s.delete(set.deleted_dir()).await;
            ui.say(&if ok { t("Deleted") } else { t("Some files could not be deleted") });
        });
    }
}

fn sum(dir: &Path) -> u64 {
    backup_core::scan::scan(dir, &Arc::new(false.into()), &|_| false).size()
}

fn result_text(r: &RestoreResult) -> String {
    let mut s = match r.restored {
        0 if r.complete() => t("Everything is already there"),
        0 => t("Nothing restored"),
        n => f("{0} restored", &[&text::files(n)]),
    };
    if r.disk_full {
        s += &t(", this PC has run out of space");
    } else if r.backup_lost {
        s += &t(", the drive is missing");
    } else if r.cancelled {
        s += &t(", then stopped");
    } else if let Some(first) = r.failed.first() {
        s += &f(", {0} not possible, first: {1}", &[&text::files(r.failed.len()), first]);
    }
    s
}
