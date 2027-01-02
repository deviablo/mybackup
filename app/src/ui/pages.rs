//! The pages of the window. Each has a function `update` that shows the current state.

use super::model::{chips, first_weekday, icon_of, saved, summary, DriveCard};
use super::rows::{Row, Rows};
use super::widgets::*;
use super::{Page, Ui};
use crate::art::{icon, look, set_icon, Art, Icon, Mood, Ring};
use crate::l10n::{f, t};
use crate::text;
use adw::prelude::*;
use backup_core::copy::near;
use backup_core::models::*;
use backup_core::scan::FileMeta;
use backup_core::service::{day, display_name};
use backup_core::set::{keep_deleted, same_name};
use chrono::{Datelike, Duration, NaiveDate};
use gtk::{glib, Align, Orientation};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

const MAX_HITS: usize = 500;

pub struct Pages {
    pub setup: Setup,
    pub home: Home,
    pub folders: Folders,
    pub drive: Drive,
    pub restore: Restore,
    pub log: Log,
}

impl Pages {
    pub fn new(ui: &Weak<Ui>) -> Self {
        Self { setup: Setup::new(ui), home: Home::new(ui), folders: Folders::new(ui), drive: Drive::new(ui), restore: Restore::new(ui), log: Log::new() }
    }
    pub fn page(&self, p: Page) -> &adw::NavigationPage {
        match p {
            Page::Home => &self.home.page,
            Page::Restore => &self.restore.page,
            Page::Log => &self.log.page,
            Page::Folders => &self.folders.page,
            Page::Drive => &self.drive.page,
        }
    }
    pub fn narrow(&self, b: &adw::Breakpoint) {
        for s in [&self.setup.split, &self.folders.split, &self.drive.split, &self.restore.split, &self.log.split] {
            s.narrow(b);
        }
        // Only decoration, and there is no room for it.
        for s in [&self.setup.split, &self.folders.split] {
            b.add_setter(&s.stage.root, "visible", Some(&false.to_value()));
        }
        self.home.narrow(b);
    }
    pub fn update_one(&self, ui: &Rc<Ui>, p: Page) {
        match p {
            Page::Home => self.home.update(ui),
            Page::Restore => self.restore.update(ui),
            Page::Log => self.log.update(ui),
            Page::Folders => self.folders.update(ui),
            Page::Drive => self.drive.update(ui),
        }
    }
    /// Only what can be seen needs to be up to date; the others follow when they are opened.
    pub fn update(&self, ui: &Rc<Ui>) {
        let seen = ui.nav.visible_page();
        let is = |p: &adw::NavigationPage| seen.as_ref() == Some(p);
        if ui.in_setup() {
            self.setup.update(ui);
            return;
        }
        self.home.update(ui);
        for p in [Page::Folders, Page::Drive, Page::Restore, Page::Log] {
            if is(self.page(p)) {
                self.update_one(ui, p);
            }
        }
    }
    pub fn progress(&self, ui: &Rc<Ui>) {
        if ui.in_setup() {
            self.setup.progress(ui);
        } else {
            self.home.progress(ui);
            self.restore.side(ui);
        }
    }
}

fn set_tone(w: &impl IsA<gtk::Widget>, m: Mood) {
    for c in ["tone-good", "tone-work", "tone-bad", "tone-away"] {
        w.remove_css_class(c);
    }
    w.add_css_class(match m {
        Mood::Good => "tone-good",
        Mood::Working | Mood::Returning => "tone-work",
        Mood::Away => "tone-away",
        _ => "tone-bad",
    });
}

// ---- Overview

struct Card {
    root: gtk::Button,
    icon: gtk::Image,
    head: gtk::Label,
    sub: gtk::Label,
}
impl Card {
    fn new(kind: Icon, f: impl Fn() + 'static) -> Self {
        let (root, icon) = (gtk::Button::builder().css_classes(["tile"]).hexpand(true).build(), icon(kind, 38));
        let (head, sub) = (line("", &["name"]), line("", &["caption", "dim-label"]));
        let (b, texts) = (hbox(14), vbox(1));
        texts.set_valign(Align::Center);
        texts.append(&head);
        texts.append(&sub);
        b.append(&icon);
        b.append(&texts);
        root.set_child(Some(&b));
        root.connect_clicked(move |_| f());
        Self { root, icon, head, sub }
    }
    fn set(&self, head: &str, sub: &str) {
        self.head.set_text(head);
        self.sub.set_text(sub);
    }
}

pub struct Home {
    pub page: adw::NavigationPage,
    stage: Stage,
    ring: Ring,
    symbol: gtk::Image,
    percent: gtk::Label,
    head: gtk::Label,
    sub: gtk::Label,
    action: gtk::Button,
    art: Art,
    buttons: gtk::Box,
    left: gtk::Box,
    cards: gtk::Box,
    folders: Card,
    drive: Card,
    time: Card,
    days: gtk::Box,
    history: gtk::Button,
}

impl Home {
    fn new(ui: &Weak<Ui>) -> Self {
        let stage = Stage::new();
        stage.root.set_vexpand(true);
        let row = hbox(0);
        row.set_vexpand(true);
        let left = vbox(0);
        margins(&left, 40, 28);
        left.set_margin_end(12);
        left.set_margin_bottom(28);
        left.set_valign(Align::Center);
        left.set_hexpand(true);
        let ring = Ring::new(92, 7.0, true);
        let symbol = gtk::Image::builder().pixel_size(32).build();
        let percent = gtk::Label::builder().css_classes(["percent", "numeric"]).build();
        let o = gtk::Overlay::builder().child(&ring.widget).halign(Align::Start).build();
        o.add_overlay(&symbol);
        o.add_overlay(&percent);
        left.append(&o);
        let head = wrapped(&["hero"]);
        head.set_margin_top(18);
        head.set_accessible_role(gtk::AccessibleRole::Heading);
        let sub = wrapped(&["soft"]);
        sub.set_lines(2);
        sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
        sub.set_margin_top(4);
        left.append(&head);
        left.append(&sub);
        let buttons = hbox(10);
        let action = button("", &["main", "pill"], on(ui, |ui| ui.act(ui.hero().act)));
        let restore = button(&t("Restore"), &["glass", "pill"], on(ui, |ui| ui.go(Page::Restore)));
        buttons.append(&action);
        buttons.append(&restore);
        buttons.set_margin_top(22);
        left.append(&buttons);
        row.append(&left);
        let art = Art::new(false);
        art.set_valign(Align::Center);
        art.set_margin_end(36);
        art.set_margin_top(16);
        art.set_margin_bottom(16);
        row.append(&art);
        stage.root.append(&row);

        let cards = hbox(12);
        cards.set_homogeneous(true);
        let folders = Card::new(Icon::Folders, on(ui, |ui| ui.go(Page::Folders)));
        let drive = Card::new(Icon::Drive, on(ui, |ui| ui.go(Page::Drive)));
        let time = Card::new(Icon::Clock, on(ui, |ui| ui.change_time()));
        for c in [&folders, &drive, &time] {
            cards.append(&c.root);
        }

        let history = gtk::Button::builder().css_classes(["tile"]).build();
        history.connect_clicked({
            let go = on(ui, |ui| ui.go(Page::Log));
            move |_| go()
        });
        let h = hbox(14);
        h.append(&line(&t("History"), &["name"]));
        h.first_child().and_downcast::<gtk::Label>().unwrap().set_ellipsize(gtk::pango::EllipsizeMode::None);
        let days = hbox(5);
        days.set_homogeneous(true);
        days.set_hexpand(true);
        h.append(&days);
        h.append(&gtk::Image::from_icon_name("go-next-symbolic"));
        history.set_child(Some(&h));

        let b = vbox(12);
        margins(&b, 20, 4);
        b.append(&stage.root);
        b.append(&cards);
        b.append(&history);
        let (page, header) = page("home", &t("My Backup"), &scroll(&b));
        let menu = gtk::gio::Menu::new();
        let (first, last) = (gtk::gio::Menu::new(), gtk::gio::Menu::new());
        first.append(Some(&t("Back up now")), Some("app.run"));
        last.append(Some(&t("About My Backup")), Some("app.about"));
        last.append(Some(&t("Quit")), Some("app.quit"));
        menu.append_section(None, &first);
        menu.append_section(None, &last);
        header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu).primary(true).tooltip_text(t("Main menu")).build());
        Self { page, stage, ring, symbol, percent, head, sub, action, art, buttons, left, cards, folders, drive, time, days, history }
    }

    fn narrow(&self, b: &adw::Breakpoint) {
        b.add_setter(&self.buttons, "orientation", Some(&Orientation::Vertical.to_value()));
        b.add_setter(&self.left, "margin-end", Some(&40.to_value()));
        b.add_setter(&self.cards, "orientation", Some(&Orientation::Vertical.to_value()));
        b.add_setter(&self.art, "visible", Some(&false.to_value()));
    }

    fn progress(&self, ui: &Rc<Ui>) {
        let h = ui.hero();
        let part = if ui.s.running() { ui.s.progress().map_or(0.0, |p| p.fraction) } else { 1.0 };
        self.ring.set(part, h.mood.tone());
        self.percent.set_text(&text::percent(part));
        self.sub.set_text(&h.sub);
        self.sub.set_visible(!h.sub.is_empty());
    }

    fn update(&self, ui: &Rc<Ui>) {
        let h = ui.hero();
        self.progress(ui);
        self.stage.set_mood(h.mood);
        set_tone(&self.symbol, h.mood);
        self.symbol.set_icon_name(Some(h.icon));
        self.symbol.set_visible(!ui.s.running());
        self.percent.set_visible(ui.s.running());
        self.head.set_text(&h.head);
        self.action.set_label(&h.label);
        self.action.set_sensitive(ui.s.running() || !ui.s.busy() && ui.st.borrow().looked);
        self.art.set_mood(h.mood);
        self.art.set_layers(&ui.layers());
        let n = ui.s.active_folders().len();
        self.folders.set(&if n == 1 { t("1 folder") } else { f("{0} folders", &[&n]) }, &ui.total_text());
        self.drive.set(&ui.s.config().drive_name.clone(), &ui.drive_text());
        set_icon(&self.drive.icon, ui.drive_icon());
        let (a, b) = ui.next_text();
        self.time.set(&a, &b);

        clear(&self.days);
        let (runs, today) = (ui.runs_by_day(), day(ui.s.now()));
        let mut ok = 0;
        for i in (0..14).rev() {
            let d = today - Duration::days(i);
            let (state, tip) = match runs.get(&d) {
                None => ("none", t("no backup")),
                Some(r) if r.iter().any(saved) => ("ok", t("backed up")),
                Some(_) => ("bad", t("not backed up")),
            };
            ok += (state == "ok") as usize;
            let b = hbox(0);
            b.set_css_classes(&["day", state]);
            b.set_tooltip_text(Some(&format!("{}: {tip}", ui.day_name(d))));
            self.days.append(&b);
        }
        self.history.update_property(&[gtk::accessible::Property::Label(&f("Open history, backed up on {0} of the last 14 days", &[&ok]))]);
    }
}

// ---- Folders

struct Tile {
    root: gtk::Button,
    icon: gtk::Image,
    tick: gtk::Image,
    name: gtk::Label,
    info: gtk::Label,
    what: Rc<RefCell<(Option<&'static str>, Option<String>)>>,
}

/// Folders to choose from, in the setup and later.
struct Tiles {
    root: gtk::FlowBox,
    all: RefCell<Vec<Tile>>,
    add: gtk::Button,
    ui: Weak<Ui>,
}

fn flow() -> gtk::FlowBox {
    gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true).min_children_per_line(2).max_children_per_line(3).row_spacing(12).column_spacing(12).valign(Align::Start).build()
}
fn put(flow: &gtk::FlowBox, w: &impl IsA<gtk::Widget>) {
    // Otherwise the Tab key would stop twice at every tile.
    let c = gtk::FlowBoxChild::builder().focusable(false).child(w).build();
    flow.append(&c);
}

impl Tiles {
    fn new(ui: &Weak<Ui>) -> Self {
        let add = gtk::Button::builder().css_classes(["tile", "add"]).tooltip_text(t("Add your own folder")).height_request(112).build();
        let b = vbox(6);
        b.set_valign(Align::Center);
        b.append(&gtk::Image::from_icon_name("list-add-symbolic"));
        b.append(&gtk::Label::new(Some(&t("Folders"))));
        add.set_child(Some(&b));
        let go = on(ui, |ui| ui.add_folder());
        add.connect_clicked(move |_| go());
        Self { root: flow(), all: Default::default(), add, ui: ui.clone() }
    }

    fn tile(&self) -> Tile {
        let what: Rc<RefCell<(Option<&'static str>, Option<String>)>> = Default::default();
        let root = gtk::Button::builder().css_classes(["tile"]).height_request(112).build();
        let w = what.clone();
        let go = on(&self.ui, move |ui| {
            let (known, alias) = w.borrow().clone();
            ui.toggle_folder(known, alias)
        });
        root.connect_clicked(move |_| go());
        let (icon, tick) = (icon(Icon::Folders, 42), gtk::Image::builder().icon_name("object-select-symbolic").css_classes(["tick"]).valign(Align::Start).halign(Align::End).hexpand(true).build());
        let top = hbox(0);
        icon.set_halign(Align::Start);
        top.append(&icon);
        top.append(&tick);
        let (name, info) = (line("", &["name"]), line("", &["caption"]));
        let b = vbox(1);
        b.append(&top);
        name.set_margin_top(8);
        b.append(&name);
        b.append(&info);
        root.set_child(Some(&b));
        Tile { root, icon, tick, name, info, what }
    }

    fn update(&self, ui: &Rc<Ui>) {
        let model = ui.tiles();
        let mut all = self.all.borrow_mut();
        if all.len() != model.len() {
            self.root.remove_all();
            if let Some(p) = self.add.parent().and_downcast::<gtk::FlowBoxChild>() {
                p.set_child(None::<&gtk::Widget>);
            }
            *all = model.iter().map(|_| self.tile()).collect();
            all.iter().for_each(|x| put(&self.root, &x.root));
            put(&self.root, &self.add);
        }
        for (x, m) in all.iter().zip(model) {
            let on = m.alias.is_some();
            set_icon(&x.icon, Icon::Sheet(look(m.known)));
            x.tick.set_opacity(if on { 1.0 } else { 0.0 });
            if on { x.root.add_css_class("on") } else { x.root.remove_css_class("on") }
            x.name.set_text(&m.name);
            x.info.set_text(&m.info);
            x.info.set_css_classes(&["caption", if m.warn { "warning" } else { "dim-label" }]);
            let path = m.path.display().to_string();
            let tip = if m.known == Some(known::REST) { format!("{path}\n{}", t("Downloads and all other folders in your home folder. Settings and data of programs are not included.")) } else { path };
            x.root.set_tooltip_text(Some(&tip));
            let state = if on { t("Selected") } else { t("Not selected") };
            x.root.update_property(&[gtk::accessible::Property::Label(&format!("{}, {}, {state}", m.name, m.info))]);
            x.root.set_sensitive(!ui.s.busy());
            x.what.replace((m.known, m.alias));
        }
    }
}

pub struct Folders {
    page: adw::NavigationPage,
    split: Split,
    tiles: Tiles,
    head: gtk::Label,
    sub: gtk::Label,
}
impl Folders {
    fn new(ui: &Weak<Ui>) -> Self {
        let (split, tiles) = (Split::new(Some(Art::new(false))), Tiles::new(ui));
        margins(&tiles.root, 2, 2);
        split.left.append(&scroll(&tiles.root));
        let foot = split.foot(2);
        let (head, sub) = (wrapped(&["big"]), wrapped(&["soft"]));
        foot.append(&head);
        foot.append(&sub);
        let (page, _) = page("folders", &t("Folders"), &split.root);
        Self { page, split, tiles, head, sub }
    }
    fn update(&self, ui: &Rc<Ui>) {
        self.tiles.update(ui);
        let mood = ui.hero().mood;
        self.split.stage.set_mood(mood);
        if let Some(a) = &self.split.art {
            a.set_mood(mood);
            a.set_layers(&ui.layers());
        }
        self.head.set_text(&ui.total_text());
        let n = ui.s.active_folders().len();
        self.sub.set_text(&if n == 1 { t("in 1 folder") } else { f("in {0} folders", &[&n]) });
    }
}

// ---- Drives

/// Everything a backup could go to, in the setup and later.
struct Drives {
    root: gtk::Box,
    list: gtk::ListBox,
    spinner: gtk::Spinner,
    shown: RefCell<Option<(Vec<DriveCard>, bool)>>,
    ui: Weak<Ui>,
}
impl Drives {
    fn new(ui: &Weak<Ui>) -> Self {
        let (root, list, spinner) = (vbox(8), list(), gtk::Spinner::new());
        let top = hbox(8);
        top.append(&line(&t("Available drives"), &["section"]));
        top.append(&spinner);
        let gap = hbox(0);
        gap.set_hexpand(true);
        top.append(&gap);
        top.append(&button(&t("Not listed?"), &["flat"], on(ui, |ui| ui.add_by_address())));
        root.append(&top);
        root.append(&list);
        Self { root, list, spinner, shown: Default::default(), ui: ui.clone() }
    }

    fn update(&self, ui: &Rc<Ui>) {
        let seeking = ui.st.borrow().seeking;
        self.spinner.set_spinning(seeking);
        self.spinner.set_visible(seeking);
        let model = (ui.drive_cards(), ui.s.unformatted());
        if self.shown.borrow().as_ref() == Some(&model) {
            return;
        }
        // Whoever uses the keyboard stays where they were.
        let focused = self.list.focus_child().and_downcast::<gtk::ListBoxRow>().map(|r| r.index());
        self.list.remove_all();
        for c in &model.0 {
            let row = adw::ActionRow::builder().use_markup(false).title(&c.name).subtitle(&c.kind).activatable(true).sensitive(c.enabled).build();
            row.add_prefix(&icon(c.icon, 38));
            let note = gtk::Label::builder().label(&c.note).css_classes(["caption", if c.tone.is_empty() { "dim-label" } else { c.tone }]).build();
            row.add_suffix(&note);
            let check = gtk::CheckButton::builder().active(c.on).can_target(false).can_focus(false).valign(Align::Center).build();
            // Alone it would be drawn as a square.
            check.set_group(Some(&gtk::CheckButton::new()));
            row.add_suffix(&check);
            let pick = c.pick.clone();
            let go = on(&self.ui, move |ui| ui.pick_drive(pick.clone()));
            row.connect_activated(move |_| go());
            self.list.append(&row);
        }
        if model.1 {
            let row = adw::ActionRow::builder().use_markup(false).title(t("New drive")).subtitle(t("Not formatted")).build();
            row.add_prefix(&icon(Icon::Raw, 38));
            row.set_tooltip_text(Some(&t("Nothing can be stored on it yet. Format it in the “Disks” app. This deletes everything on it.")));
            self.list.append(&row);
        }
        if model.0.is_empty() && !model.1 {
            let row = adw::ActionRow::builder().use_markup(false).title(t("Waiting for a drive or USB stick…")).build();
            row.add_prefix(&gtk::Spinner::builder().spinning(true).build());
            self.list.append(&row);
        }
        if let Some(r) = focused.and_then(|i| self.list.row_at_index(i)) {
            r.grab_focus();
        }
        self.shown.replace(Some(model));
    }
}

pub fn time_rows(ui: &Rc<Ui>, group: &adw::PreferencesGroup, hint: &gtk::Label) -> Rc<dyn Fn()> {
    let switch = adw::SwitchRow::builder().title(t("Back up every day")).active(ui.automatic()).build();
    let hours: Vec<String> = (0..24).map(text::hour).collect();
    let names: Vec<&str> = hours.iter().map(|s| s.as_str()).collect();
    let combo = adw::ComboRow::builder().title(t("Time")).model(&gtk::StringList::new(&names)).selected(ui.hour()).build();
    group.add(&switch);
    group.add(&combo);
    let show = {
        let (ui, combo, hint) = (Rc::downgrade(ui), combo.clone(), hint.clone());
        Rc::new(move || {
            let Some(ui) = ui.upgrade() else { return };
            let on = ui.automatic();
            combo.set_visible(on);
            hint.set_text(&if on { t("The app starts by itself after you sign in. If the PC was off, the backup catches up.") } else { t("You start every backup yourself. The app reminds you after 14 days.") });
        })
    };
    show();
    let (u, s) = (Rc::downgrade(ui), show.clone());
    switch.connect_active_notify(move |x| {
        if let Some(ui) = u.upgrade() {
            ui.set_automatic(x.is_active());
            s();
        }
    });
    let u = Rc::downgrade(ui);
    combo.connect_selected_notify(move |x| {
        if let Some(ui) = u.upgrade() {
            ui.set_hour(x.selected());
        }
    });
    show
}

pub struct Drive {
    page: adw::NavigationPage,
    split: Split,
    drives: Drives,
    old: gtk::Box,
    name: gtk::Label,
    free: gtk::Label,
    space: gtk::Box,
    bar: gtk::DrawingArea,
    parts: Rc<RefCell<Vec<(f64, u32)>>>,
}
impl Drive {
    fn new(ui: &Weak<Ui>) -> Self {
        let (split, drives, old) = (Split::new(Some(Art::new(true))), Drives::new(ui), vbox(8));
        let b = vbox(16);
        margins(&b, 2, 2);
        b.append(&drives.root);
        b.append(&old);
        split.left.append(&scroll(&b));
        let foot = split.foot(2);
        let (name, free, space) = (line("", &["soft"]), wrapped(&["big"]), vbox(6));
        foot.append(&name);
        foot.append(&free);
        foot.append(&space);
        let parts: Rc<RefCell<Vec<(f64, u32)>>> = Default::default();
        let bar = gtk::DrawingArea::builder().content_height(10).margin_top(14).margin_bottom(8).css_classes(["bar"]).build();
        let p = parts.clone();
        bar.set_draw_func(move |_, cr, w, h| {
            let (w, h) = (w as f64, h as f64);
            let r = h / 2.0;
            cr.arc(r, r, r, std::f64::consts::FRAC_PI_2, -std::f64::consts::FRAC_PI_2);
            cr.arc(w - r, r, r, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
            cr.close_path();
            cr.clip();
            crate::art::color(cr, 0xFFFFFF, 0.16);
            cr.paint().unwrap();
            let mut x = 0.0;
            for (share, c) in p.borrow().iter() {
                let wide = share * w;
                crate::art::color(cr, *c, if *c == 0xFFFFFF { 0.55 } else { 1.0 });
                cr.rectangle(x, 0.0, (wide - 2.0).max(1.0), h);
                cr.fill().unwrap();
                x += wide;
            }
        });
        let (page, _) = page("drive", &t("Drive"), &split.root);
        Self { page, split, drives, old, name, free, space, bar, parts }
    }

    fn update(&self, ui: &Rc<Ui>) {
        self.drives.update(ui);
        let mood = ui.drive_mood();
        self.split.stage.set_mood(mood);
        if let Some(a) = &self.split.art {
            a.set_mood(mood);
        }
        self.name.set_text(&ui.s.config().drive_name.clone());
        self.free.set_text(&ui.drive_text());

        clear(&self.space);
        let (sizes, drive) = (ui.st.borrow().sizes, ui.s.target_drive().filter(|d| d.size > 0));
        if let (Some((own, deleted, other)), Some(d)) = (sizes, drive) {
            let mut list = vec![(t("Other files"), d.size.saturating_sub(d.free + own + deleted + other), 0xFFFFFF), (t("Backup"), own, 0x6FDCFF), (t("Deleted and older"), deleted, 0xFFB27A)];
            if other > 0 {
                list.push((t("Older backups"), other, 0x5DF2B0));
            }
            let share = |n: u64| if n == 0 { 0.0 } else { (n as f64 / d.size as f64).max(0.008) };
            self.parts.replace(list.iter().filter(|x| x.1 > 0).map(|x| (share(x.1), x.2)).collect());
            self.bar.queue_draw();
            self.space.append(&self.bar);
            for (name, n, c) in list {
                let row = hbox(10);
                let dot = gtk::DrawingArea::builder().content_width(10).content_height(10).valign(Align::Center).build();
                dot.set_draw_func(move |_, cr, _, _| {
                    cr.arc(5.0, 5.0, 5.0, 0.0, std::f64::consts::TAU);
                    crate::art::color(cr, c, if c == 0xFFFFFF { 0.55 } else { 1.0 });
                    cr.fill().unwrap();
                });
                row.append(&dot);
                let l = line(&name, &[]);
                l.set_hexpand(true);
                row.append(&l);
                row.append(&line(&text::size(n), &["soft", "numeric"]));
                self.space.append(&row);
            }
        }

        clear(&self.old);
        let Some(target) = ui.s.target() else { return };
        let mine = ui.s.pc().name();
        let old: Vec<_> = ui.st.borrow().foreign.iter().filter(|x| x.drive_root == target.drive_root && (ui.s.net_target().is_none() || x.info.pc == mine)).cloned().collect();
        if old.is_empty() {
            return;
        }
        self.old.append(&line(&t("Older backups"), &["section"]));
        let list = list();
        for x in old {
            let row = adw::ActionRow::builder().use_markup(false).title(foreign_when(ui, &x)).subtitle(foreign_info(ui, &x)).build();
            let weak = Rc::downgrade(ui);
            for (text, enabled, delete) in [(t("Get files"), true, false), (t("Delete"), !ui.in_use_elsewhere(&x), true)] {
                let set = x.clone();
                let b = button(&text, &[], on(&weak, move |ui| if delete { ui.delete_foreign(set.clone()) } else { ui.fetch_foreign(set.clone()) }));
                b.set_valign(Align::Center);
                b.set_sensitive(enabled && ui.can_change());
                row.add_suffix(&b);
            }
            list.append(&row);
        }
        self.old.append(&list);
    }
}

fn foreign_when(ui: &Ui, x: &backup_core::BackupSet) -> String {
    x.info.last_completed.map(|l| text::cap(&text::when(l, ui.s.now()))).unwrap_or_else(|| t("Incomplete"))
}
fn foreign_info(ui: &Ui, x: &backup_core::BackupSet) -> String {
    let mut parts = vec![];
    if ui.in_setup() {
        parts.extend(ui.s.drives().iter().find(|d| d.root == x.drive_root).map(display_name));
    }
    let st = ui.st.borrow();
    parts.extend(st.foreign_sizes.get(&x.root).map(|n| text::size(*n)));
    // The name only helps if there is something to mix up.
    if st.foreign.len() > 1 || x.info.pc != ui.s.pc().name() {
        parts.push(x.info.pc.clone());
    }
    parts.join(", ")
}

// ---- Setup

pub struct Setup {
    pub page: adw::NavigationPage,
    split: Split,
    title: gtk::Label,
    stack: gtk::Stack,
    tiles: Tiles,
    drives: Drives,
    time: adw::PreferencesGroup,
    time_hint: gtk::Label,
    time_ready: Cell<bool>,
    found: gtk::ListBox,
    ring: Ring,
    percent: gtk::Label,
    recover: gtk::Label,
    steps: gtk::Box,
    dots: [gtk::Box; 2],
    hint: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    slogan: gtk::Label,
}
impl Setup {
    fn new(ui: &Weak<Ui>) -> Self {
        let split = Split::new(Some(Art::new(false)));
        let title = wrapped(&["title-1"]);
        split.left.append(&title);
        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).vexpand(true).build();
        let tiles = Tiles::new(ui);
        margins(&tiles.root, 2, 2);
        stack.add_named(&scroll(&tiles.root), Some("folders"));

        let (drives, time, time_hint) = (Drives::new(ui), adw::PreferencesGroup::new(), wrapped(&["caption", "dim-label"]));
        let b = vbox(16);
        margins(&b, 2, 2);
        b.append(&drives.root);
        let x = vbox(8);
        x.append(&line(&t("Automatic backup"), &["section"]));
        x.append(&time);
        x.append(&time_hint);
        b.append(&x);
        stack.add_named(&scroll(&b), Some("drive"));

        let found = list();
        let b = vbox(12);
        margins(&b, 2, 2);
        b.append(&found);
        let l = wrapped(&["caption", "dim-label"]);
        l.set_text(&t("Bringing files back never overwrites anything already on this PC. If you start new, the old backup stays where it is."));
        b.append(&l);
        stack.add_named(&scroll(&b), Some("found"));

        let (ring, percent) = (Ring::new(148, 9.0, false), gtk::Label::builder().css_classes(["title-1", "numeric"]).build());
        let o = gtk::Overlay::builder().child(&ring.widget).halign(Align::Center).build();
        o.add_overlay(&percent);
        let recover = wrapped(&[]);
        recover.set_justify(gtk::Justification::Center);
        recover.set_xalign(0.5);
        let b = vbox(18);
        b.set_valign(Align::Center);
        b.append(&o);
        b.append(&recover);
        stack.add_named(&b, Some("recover"));
        split.left.append(&stack);

        let bottom = hbox(10);
        let steps = hbox(6);
        steps.set_hexpand(true);
        let dots = [hbox(0), hbox(0)];
        for d in &dots {
            d.add_css_class("step");
            d.set_valign(Align::Center);
            steps.append(d);
        }
        let hint = line("", &["dim-label"]);
        hint.set_margin_start(8);
        steps.append(&hint);
        let back = button("", &["pill"], on(ui, |ui| ui.setup_back()));
        let next = button("", &["suggested-action", "pill"], on(ui, |ui| ui.setup_next()));
        for x in [steps.upcast_ref::<gtk::Widget>(), back.upcast_ref(), next.upcast_ref()] {
            bottom.append(x);
        }
        split.left.append(&bottom);

        let foot = split.foot(0);
        let (a, slogan) = (label(&["slogan"]), label(&["slogan"]));
        a.set_text(&t("Set up once."));
        for l in [&a, &slogan] {
            l.set_xalign(0.5);
            l.set_justify(gtk::Justification::Center);
            l.set_wrap(true);
            foot.append(l);
        }
        let (page, _) = page("setup", &t("My Backup"), &split.root);
        Self { page, split, title, stack, tiles, drives, time, time_hint, time_ready: Cell::new(false), found, ring, percent, recover, steps, dots, hint, back, next, slogan }
    }

    fn progress(&self, ui: &Rc<Ui>) {
        let part = ui.s.progress().map_or(0.0, |p| p.fraction);
        self.ring.set(part, if ui.s.has_target() { 0x3584E4 } else { 0xE0762F });
        self.percent.set_text(&text::percent(part));
    }

    fn update(&self, ui: &Rc<Ui>) {
        if !self.time_ready.replace(true) {
            time_rows(ui, &self.time, &self.time_hint);
        }
        let (recover, found) = (ui.step_recover(), ui.step_found());
        let drive = !recover && !found && ui.st.borrow().drive_step;
        let folders = !recover && !found && !drive;
        let failed = recover && !ui.s.busy() && ui.st.borrow().recovery.as_ref().is_some_and(|r| !r.complete());
        let many = ui.st.borrow().foreign.len() > 1;
        self.title.set_text(&if recover {
            t("Your files are coming back")
        } else if found && many {
            t("Your backups are still here")
        } else if found {
            t("Your backup is still here")
        } else if folders {
            t("What do you want to back up?")
        } else {
            t("Where should the backup go?")
        });
        self.stack.set_visible_child_name(if recover { "recover" } else if found { "found" } else if folders { "folders" } else { "drive" });
        self.tiles.update(ui);
        if drive {
            self.drives.update(ui);
        }
        if found {
            self.update_found(ui);
        }
        self.progress(ui);
        self.recover.set_text(&self.recover_text(ui));
        self.recover.set_css_classes(&[if failed { "warning" } else { "dim-label" }]);

        let any = !ui.st.borrow().setup_folders.is_empty();
        let has_drive = ui.setup_drive().is_some();
        self.steps.set_opacity(if folders || drive { 1.0 } else { 0.0 });
        self.steps.update_property(&[gtk::accessible::Property::Label(&if folders { t("Step 1 of 2") } else { t("Step 2 of 2") })]);
        for (d, on) in self.dots.iter().zip([folders, drive]) {
            d.set_css_classes(if on { &["step", "on"] } else { &["step"] });
        }
        self.hint.set_text(&if any { ui.total_text() } else { t("Choose at least one folder") });
        self.next.set_label(&if found { t("Bring files back") } else if folders { t("Next") } else if drive { t("Start backup") } else { t("Continue anyway") });
        self.back.set_label(&if found { t("Start new") } else if recover { t("Try again") } else { t("Back") });
        self.next.set_visible(!recover || failed);
        self.back.set_visible(found || drive || failed || folders && !ui.st.borrow().foreign.is_empty());
        self.next.set_sensitive(if folders { any } else { !drive || has_drive });
        let mood = if recover { if ui.s.has_target() { Mood::Returning } else { Mood::Missing } } else if drive && !has_drive { Mood::Missing } else { Mood::Good };
        self.split.stage.set_mood(mood);
        if let Some(a) = &self.split.art {
            a.set_mood(mood);
            a.set_layers(&ui.layers());
        }
        self.slogan.set_text(&if ui.automatic() { t("Backed up daily.") } else { t("Backed up with a click.") });
    }

    fn recover_text(&self, ui: &Ui) -> String {
        if ui.s.busy() {
            return t("Please keep the drive connected");
        }
        match &ui.st.borrow().recovery {
            Some(r) if r.disk_full => t("There is not enough space on this PC"),
            Some(r) if r.backup_lost => t("Connect the drive again"),
            Some(r) if !r.failed.is_empty() => f("{0} could not be brought back, first: {1}", &[&text::files(r.failed.len()), &r.failed[0]]),
            _ => String::new(),
        }
    }

    fn update_found(&self, ui: &Rc<Ui>) {
        self.found.remove_all();
        let (all, picked) = {
            let st = ui.st.borrow();
            (st.foreign.clone(), st.foreign_pick)
        };
        let group = gtk::CheckButton::new();
        for (i, x) in all.iter().enumerate() {
            let row = adw::ActionRow::builder().use_markup(false).title(foreign_when(ui, x)).subtitle(foreign_info(ui, x)).activatable(true).build();
            let kind = ui.s.drives().iter().find(|d| d.root == x.drive_root).map_or(Icon::Drive, |d| icon_of(d.kind));
            row.add_prefix(&icon(kind, 40));
            let c = gtk::CheckButton::builder().active(i == picked).group(&group).can_target(false).can_focus(false).valign(Align::Center).build();
            row.add_suffix(&c);
            let go = on(&Rc::downgrade(ui), move |ui| {
                ui.st.borrow_mut().foreign_pick = i;
                ui.refresh();
            });
            row.connect_activated(move |_| go());
            self.found.append(&row);
        }
    }
}

// ---- Restore

type Picks = Vec<(Rc<Cell<bool>>, String, String, bool, u64)>;

pub struct Restore {
    page: adw::NavigationPage,
    split: Split,
    search: gtk::SearchEntry,
    top: gtk::Box,
    tabs: gtk::Box,
    current: gtk::ToggleButton,
    deleted: gtk::ToggleButton,
    path: gtk::Box,
    path_name: gtk::Label,
    stack: gtk::Stack,
    folders: gtk::FlowBox,
    rows: Rows,
    empty: gtk::Label,
    head: gtk::Label,
    sub: gtk::Label,
    main: gtk::Button,
    second: gtk::Button,
    /// The rows on screen: ticked, folder, path, is it a folder, size.
    picks: RefCell<Picks>,
    rows_head: RefCell<(String, String)>,
    fresh: Cell<bool>,
}

impl Restore {
    fn new(ui: &Weak<Ui>) -> Self {
        let split = Split::new(Some(Art::new(false)));
        let top = hbox(10);
        let tabs = hbox(0);
        tabs.add_css_class("linked");
        let current = gtk::ToggleButton::builder().label(t("Files")).active(true).build();
        let deleted = gtk::ToggleButton::builder().group(&current).build();
        tabs.append(&current);
        tabs.append(&deleted);
        let show = on(ui, |ui| {
            let on = ui.pages.restore.deleted.is_active();
            ui.st.borrow_mut().show_deleted = on;
            ui.pages.restore.outdate();
            ui.refresh();
        });
        deleted.connect_toggled(move |_| show());
        let path = hbox(6);
        let up = gtk::Button::builder().icon_name("go-up-symbolic").css_classes(["flat"]).tooltip_text(t("Up one folder")).build();
        let go = on(ui, |ui| ui.folder_up());
        up.connect_clicked(move |_| go());
        let path_name = line("", &["title-4"]);
        path.append(&up);
        path.append(&path_name);
        let search = gtk::SearchEntry::builder().hexpand(true).halign(Align::End).placeholder_text(t("Search")).search_delay(250).build();
        // GTK has a text of its own here, which is English on systems without its language files.
        if let Some(clear) = search.last_child() {
            clear.set_tooltip_text(Some(&t("Clear search")));
        }
        let find = on(ui, |ui| {
            let q = ui.pages.restore.search.text().trim().to_string();
            if ui.st.borrow().query != q {
                ui.st.borrow_mut().query = q;
                ui.pages.restore.outdate();
                ui.refresh();
            }
        });
        search.connect_search_changed(move |_| find());
        top.append(&tabs);
        top.append(&path);
        top.append(&search);
        split.left.append(&top);

        let stack = gtk::Stack::builder().vexpand(true).build();
        let folders = flow();
        margins(&folders, 2, 2);
        stack.add_named(&scroll(&folders), Some("folders"));
        let rows = Rows::new(on(ui, |ui| ui.pages.restore.side(ui)));
        stack.add_named(&rows.root, Some("rows"));
        let empty = wrapped(&["dim-label"]);
        empty.set_xalign(0.5);
        empty.set_justify(gtk::Justification::Center);
        stack.add_named(&empty, Some("empty"));
        split.left.append(&stack);

        let foot = split.foot(4);
        let (head, sub) = (wrapped(&["big"]), wrapped(&["soft"]));
        let main = button("", &["main", "pill"], on(ui, |ui| ui.pages.restore.main(ui)));
        let second = button("", &["glass", "pill"], on(ui, |ui| ui.pages.restore.second(ui)));
        main.set_margin_top(12);
        second.set_margin_top(6);
        for x in [head.upcast_ref::<gtk::Widget>(), sub.upcast_ref(), main.upcast_ref(), second.upcast_ref()] {
            foot.append(x);
        }
        let (page, _) = page("restore", &t("Restore"), &split.root);
        Self {
            page, split, search, top, tabs, current, deleted, path, path_name, stack, folders, rows, empty, head, sub, main, second,
            picks: Default::default(), rows_head: Default::default(), fresh: Cell::new(false),
        }
    }

    pub fn clear_search(&self) {
        self.search.set_text("");
        if !self.current.is_active() && self.page.parent().is_none() {
            self.current.set_active(true);
        }
    }
    pub fn outdate(&self) {
        self.fresh.set(false);
    }

    fn update(&self, ui: &Rc<Ui>) {
        self.side(ui);
        let (loading, alias, dir, deleted, query) = {
            let st = ui.st.borrow();
            (st.loading || st.index.is_none(), st.alias.clone(), st.dir.clone(), st.show_deleted, st.query.clone())
        };
        let there = ui.s.has_target();
        self.top.set_visible(there);
        self.tabs.set_visible(alias.is_none());
        self.path.set_visible(alias.is_some());
        self.path_name.set_text(&alias.as_ref().map(|a| if dir.is_empty() { ui.name(a) } else { dir.rsplit('/').next().unwrap_or_default().to_string() }).unwrap_or_default());
        let empty = |text: String| {
            self.empty.set_text(&text);
            self.stack.set_visible_child_name("empty");
        };
        if !there || loading {
            self.outdate();
            empty(if there { t("Reading files") } else { String::new() });
            return;
        }
        if self.fresh.replace(true) {
            return;
        }
        let n = self.hits(ui).len();
        self.deleted.set_label(&if n == 0 { t("Deleted") } else { f("Deleted {0:N0}", &[&n]) });
        self.picks.borrow_mut().clear();
        if deleted {
            if n == 0 {
                empty(t("Nothing here"));
            } else {
                self.build_deleted(ui);
            }
        } else if alias.is_none() && query.is_empty() {
            if self.build_folders(ui) { self.stack.set_visible_child_name("folders") } else { empty(t("Nothing backed up yet")) }
        } else if self.build_rows(ui, alias.as_deref(), &dir, &query) {
            self.stack.set_visible_child_name("rows");
        } else {
            empty(t("Nothing found"));
        }
        self.side(ui);
    }

    fn build_folders(&self, ui: &Rc<Ui>) -> bool {
        self.folders.remove_all();
        let folders = ui.s.config().folders.clone();
        let st = ui.st.borrow();
        let mut all: Vec<(&String, u64)> = st.index.iter().flatten().filter(|x| !x.1.files.is_empty()).map(|x| (x.0, x.1.size())).collect();
        all.sort_by_key(|x| folders.iter().position(|y| same_name(&y.alias, x.0)).unwrap_or(999));
        let any = !all.is_empty();
        for (alias, size) in all {
            let x = folders.iter().find(|y| same_name(&y.alias, alias));
            let root = gtk::Button::builder().css_classes(["tile"]).height_request(112).build();
            let b = vbox(1);
            let i = icon(Icon::Sheet(look(x.and_then(|x| x.known.as_deref()))), 42);
            i.set_halign(Align::Start);
            b.append(&i);
            let name = line(&x.map(super::model::folder_name).unwrap_or_else(|| alias.clone()), &["name"]);
            name.set_margin_top(8);
            b.append(&name);
            b.append(&line(&if x.is_some_and(|x| x.active) { text::size(size) } else { t("No longer backed up") }, &["caption", "dim-label"]));
            root.set_child(Some(&b));
            let a = alias.clone();
            let go = on(&Rc::downgrade(ui), move |ui| ui.open_folder(Some(a.clone()), String::new()));
            root.connect_clicked(move |_| go());
            put(&self.folders, &root);
        }
        any
    }

    /// Files and folders of one place, or everything that matches the search.
    fn build_rows(&self, ui: &Rc<Ui>, alias: Option<&str>, dir: &str, query: &str) -> bool {
        let st = ui.st.borrow();
        let Some(index) = &st.index else { return false };
        let below = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        let mut rows: Vec<Rc<Row>> = vec![];
        let mut picks = vec![];
        let weak = Rc::downgrade(ui);
        let mut file = |alias: &str, rel: &str, m: &FileMeta, path: bool| {
            let on_ = Rc::new(Cell::new(false));
            picks.push((on_.clone(), alias.to_string(), rel.to_string(), false, m.size));
            let (up, name) = rel.rsplit_once('/').unwrap_or(("", rel));
            let place = ui.s.config().folders.iter().find(|x| same_name(&x.alias, alias)).and_then(|x| x.resolve(&**ui.s.pc())).map(|r| r.join(rel));
            let meta = *m;
            let state = move || {
                let Some(p) = &place else { return Default::default() };
                match std::fs::metadata(p) {
                    Err(_) => (t("Deleted"), true),
                    Ok(x) if x.len() == meta.size && near(FileMeta::of(&x).modified, meta.modified) => Default::default(),
                    Ok(_) => (t("Newer on the PC"), true),
                }
            };
            let date = chrono::DateTime::from_timestamp_millis(m.modified).map(|d| text::date(d.fixed_offset())).unwrap_or_default();
            let subtitle = if !path { String::new() } else if up.is_empty() { ui.name(alias) } else { format!("{}/{up}", ui.name(alias)) };
            Rc::new(Row { title: name.into(), subtitle, note: Some(Box::new(state)), size: text::size(m.size), date, on: Some(on_), ..Default::default() })
        };
        let head;
        let mut note = String::new();
        if !query.is_empty() {
            let q = query.to_lowercase();
            let mut hits: Vec<(&String, &String, &FileMeta)> = index
                .iter()
                .filter(|x| alias.is_none_or(|a| a == x.0))
                .flat_map(|x| x.1.files.iter().map(move |y| (x.0, y.0, y.1)))
                .filter(|x| x.1.starts_with(&below) && x.1.rsplit('/').next().unwrap_or_default().to_lowercase().contains(&q))
                .collect();
            hits.sort_by_key(|x| x.1.rsplit('/').next().unwrap_or_default().to_lowercase());
            rows.extend(hits.iter().take(MAX_HITS).map(|x| file(x.0, x.1, x.2, true)));
            head = if hits.len() == 1 { t("1 result") } else { f("{0:N0} results", &[&hits.len()]) };
            if hits.len() > MAX_HITS {
                note = f("Showing the first {0}", &[&MAX_HITS]);
            }
        } else {
            let Some((alias, scan)) = alias.and_then(|a| index.get_key_value(a)) else { return false };
            let mut dirs: BTreeMap<String, (String, u64)> = BTreeMap::new();
            let mut files: Vec<(&str, &String, &FileMeta)> = vec![];
            let mut count = 0;
            for (rel, m) in &scan.files {
                let Some(rest) = rel.strip_prefix(&below) else { continue };
                count += 1;
                match rest.split_once('/') {
                    Some((d, _)) => dirs.entry(format!("{}\0{d}", d.to_lowercase())).or_insert_with(|| (d.to_string(), 0)).1 += m.size,
                    None => files.push((rest, rel, m)),
                }
            }
            files.sort_by_key(|x| x.0.to_lowercase());
            let files: Vec<Rc<Row>> = files.into_iter().map(|x| file(alias, x.1, x.2, false)).collect();
            for (name, size) in dirs.into_values() {
                let on_ = Rc::new(Cell::new(false));
                let rel = format!("{below}{name}");
                picks.push((on_.clone(), alias.clone(), rel.clone(), true, size));
                let (a, w) = (alias.clone(), weak.clone());
                let open = on(&w, move |ui| ui.open_folder(Some(a.clone()), rel.clone()));
                rows.push(Rc::new(Row { folder: true, title: name, size: text::size(size), on: Some(on_), open: Some(Rc::new(open)), ..Default::default() }));
            }
            rows.extend(files);
            head = text::files(count);
        }
        let any = !rows.is_empty();
        self.rows.set(rows);
        self.picks.replace(picks);
        self.rows_head.replace((head, note));
        any
    }

    fn hits(&self, ui: &Ui) -> Vec<backup_core::DeletedFile> {
        let st = ui.st.borrow();
        let q = st.query.to_lowercase();
        st.deleted.iter().filter(|d| q.is_empty() || d.rel.rsplit('/').next().unwrap_or_default().to_lowercase().contains(&q)).cloned().collect()
    }

    fn build_deleted(&self, ui: &Rc<Ui>) {
        let weak = Rc::downgrade(ui);
        let rows = self.hits(ui).into_iter().map(|d| {
            let left = (d.since + keep_deleted() - ui.s.now()).num_seconds();
            let days = (left as f64 / 86400.0).ceil() as i64;
            let note = if days <= 0 { t("Expiring") } else { f("{0} left", &[&text::days(days as usize)]) };
            let (up, name) = d.rel.rsplit_once('/').unwrap_or(("", &d.rel));
            let mut subtitle = ui.name(&d.alias);
            if !up.is_empty() {
                subtitle = format!("{subtitle}/{up}");
            }
            if d.old_version {
                subtitle += &t(", older version");
            }
            let title = name.to_string();
            let go = on(&weak, move |ui| ui.restore_deleted(&d));
            Rc::new(Row { title, subtitle, note: Some(Box::new(move || (note.clone(), days <= 3))), button: Some(("edit-undo-symbolic", t("Restore"), Rc::new(go))), ..Default::default() })
        });
        self.rows.set(rows.collect());
        self.stack.set_visible_child_name("rows");
    }

    // ---- The blue panel next to the list: what this is about, and the buttons for it

    fn ticked(&self) -> Vec<(String, String, bool, u64)> {
        self.picks.borrow().iter().filter(|p| p.0.get()).map(|p| (p.1.clone(), p.2.clone(), p.3, p.4)).collect()
    }

    fn main(&self, ui: &Rc<Ui>) {
        let (alias, dir) = {
            let st = ui.st.borrow();
            (st.alias.clone(), st.dir.clone())
        };
        let on: Vec<_> = self.ticked().into_iter().map(|x| (x.0, x.1, x.2)).collect();
        match alias {
            _ if !on.is_empty() => ui.restore_picked(&on),
            Some(a) => ui.restore_picked(&[(a, dir, true)]),
            None => ui.restore_all(),
        }
    }

    fn second(&self, ui: &Rc<Ui>) {
        if ui.s.busy() {
            ui.s.cancel();
        } else if ui.st.borrow().show_deleted {
            ui.delete_forever();
        } else {
            let picks = self.picks.borrow();
            let on = !picks.iter().all(|p| p.0.get());
            picks.iter().for_each(|p| p.0.set(on));
            drop(picks);
            self.rows.show_ticks();
            self.side(ui);
        }
    }

    fn side(&self, ui: &Rc<Ui>) {
        let s = &ui.s;
        let (index, alias, query, deleted) = {
            let st = ui.st.borrow();
            (st.index.as_ref().filter(|_| !st.loading).map(|i| i.values().map(|x| x.files.len()).sum::<usize>()), st.alias.clone(), st.query.clone(), st.show_deleted)
        };
        let mut mood = Mood::Good;
        let (mut main, mut second): (Option<(String, bool)>, Option<String>) = (None, None);
        let (head, sub);
        let away = || if ui.calm() { Mood::Away } else { Mood::Missing };
        if s.busy() {
            mood = Mood::Returning;
            let p = s.progress();
            head = p.as_ref().filter(|p| p.total > 0).map(|p| f("{0:N0} of {1:N0}", &[&p.done, &p.total])).unwrap_or_else(|| t("Preparing"));
            sub = p.map(|p| p.file).unwrap_or_default();
            second = Some(t("Stop"));
        } else if !s.has_target() && !s.running() && ui.st.borrow().looked {
            let drive = s.config().drive_name.clone();
            if s.empty_drive().is_some() {
                mood = Mood::Bad;
                (head, sub) = (t("Backup not found"), f("The “Backup” folder is missing on {0}", &[&drive]));
            } else if let Some(n) = s.net_target() {
                mood = away();
                (head, sub) = (f("{0} not reachable", &[&n.name]), t("Is the device on? Are you at home?"));
            } else {
                mood = away();
                (head, sub) = (t("Drive is missing"), f("Connect {0}", &[&drive]));
            }
        } else if let Some(files) = index {
            if deleted {
                let n = self.hits(ui).len();
                (head, sub) = (text::files(n), if n == 0 { t("Deleted files stay here for 30 days") } else { t("Available for up to 30 days") });
                second = (n > 0 && query.is_empty()).then(|| t("Delete all"));
            } else if alias.is_some() || !query.is_empty() {
                let on = self.ticked();
                let picks = self.picks.borrow();
                let (h, note) = self.rows_head.borrow().clone();
                if on.is_empty() {
                    let size = picks.iter().map(|p| p.4).sum();
                    (head, sub) = (h, if note.is_empty() { text::size(size) } else { note });
                    main = Some((if query.is_empty() { t("Restore all") } else { t("Restore") }, query.is_empty() && !picks.is_empty()));
                } else {
                    (head, sub) = (f("{0:N0} selected", &[&on.len()]), text::size(on.iter().map(|x| x.3).sum()));
                    main = Some((f("Restore {0:N0}", &[&on.len()]), true));
                }
                second = (!picks.is_empty()).then(|| if on.len() == picks.len() { t("Clear selection") } else { t("Select all") });
            } else if files == 0 {
                (head, sub) = (text::files(0), t("Nothing backed up yet"));
            } else {
                let last = s.active_folders().iter().filter_map(|x| s.saved_at(x)).min();
                (head, sub) = (text::files(files), last.map(|l| f("As of: {0}", &[&text::when(l, s.now())])).unwrap_or_default());
                main = Some((t("Restore all"), true));
            }
        } else {
            (head, sub) = (t("One moment"), t("Reading files"));
        }
        self.head.set_text(&head);
        self.sub.set_text(&sub);
        self.main.set_visible(main.is_some());
        if let Some((text, on)) = main {
            self.main.set_label(&text);
            self.main.set_sensitive(on && ui.can_change());
        }
        self.second.set_visible(second.is_some());
        self.second.set_label(&second.unwrap_or_default());
        self.split.stage.set_mood(mood);
        if let Some(a) = &self.split.art {
            a.set_mood(mood);
            a.set_layers(&ui.layers());
        }
    }
}

// ---- History

pub struct Log {
    page: adw::NavigationPage,
    split: Split,
    list: gtk::ListBox,
    empty: gtk::Label,
    calendar: gtk::Grid,
    head: gtk::Label,
    sub: gtk::Label,
}
impl Log {
    fn new() -> Self {
        let (split, list) = (Split::new(None), list());
        let b = vbox(0);
        margins(&b, 2, 2);
        b.append(&list);
        let empty = wrapped(&["dim-label"]);
        empty.set_text(&t("Nothing backed up yet"));
        b.append(&empty);
        split.left.append(&scroll(&b));
        let calendar = gtk::Grid::builder().row_spacing(8).column_spacing(8).halign(Align::Center).margin_top(24).build();
        split.stage.root.append(&calendar);
        let foot = split.foot(2);
        let (head, sub) = (wrapped(&["huge"]), wrapped(&["soft"]));
        foot.append(&head);
        foot.append(&sub);
        let (page, _) = page("log", &t("History"), &split.root);
        Self { page, split, list, empty, calendar, head, sub }
    }

    fn update(&self, ui: &Rc<Ui>) {
        self.list.remove_all();
        let weak = Rc::downgrade(ui);
        let log: Vec<LogEntry> = ui.s.log().iter().map(|l| LogEntry { items: vec![], ..l.clone() }).collect();
        self.list.set_visible(!log.is_empty());
        self.empty.set_visible(log.is_empty());
        for l in log {
            let row = adw::ActionRow::builder().use_markup(false).title(ui.span(&l)).activatable(true).build();
            let quiet = l.outcome == Outcome::NoChanges;
            let dot = hbox(0);
            dot.set_css_classes(&["dot", if !saved(&l) || l.outcome == Outcome::Hint { "warn" } else if quiet { "quiet" } else { "ok" }]);
            dot.set_valign(Align::Center);
            row.add_prefix(&dot);
            for (text, kind) in chips(&l) {
                row.add_suffix(&chip(&text, kind));
            }
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.set_tooltip_text(Some(&summary(&l)));
            let go = on(&weak, move |ui| ui.show_entry(&l));
            row.connect_activated(move |_| go());
            self.list.append(&row);
        }
        let (a, b) = ui.log_text();
        self.head.set_text(&a);
        self.sub.set_text(&b);
        fill_calendar(ui, &self.calendar);
    }
}

fn fill_calendar(ui: &Rc<Ui>, grid: &gtk::Grid) {
    while let Some(c) = grid.first_child() {
        grid.remove(&c);
    }
    let (runs, today, start) = (ui.runs_by_day(), day(ui.s.now()), first_weekday());
    let first = today - Duration::days(28 + ((today.weekday().num_days_from_sunday() + 7 - start) % 7) as i64);
    for i in 0..7 {
        let d: NaiveDate = first + Duration::days(i);
        let name = glib::DateTime::from_local(d.year(), d.month() as i32, d.day() as i32, 12, 0, 0.0).and_then(|x| x.format("%a")).map(|s| s.trim_end_matches('.').to_string()).unwrap_or_default();
        grid.attach(&gtk::Label::builder().label(name).css_classes(["soft", "caption"]).build(), i as i32, 0, 1, 1);
    }
    let weak = Rc::downgrade(ui);
    for i in 0..35 {
        let d = first + Duration::days(i);
        let on_day = runs.get(&d);
        let ok: Vec<&LogEntry> = on_day.into_iter().flatten().filter(|l| saved(l)).collect();
        let pick = ok.iter().find(|l| !l.items.is_empty()).or(ok.first()).copied().or(on_day.and_then(|r| r.first())).cloned();
        let state = if d > today { "future" } else if on_day.is_none() { "none" } else if ok.is_empty() { "bad" } else { "ok" };
        let tip = if d > today { t("not yet due") } else { pick.as_ref().map(summary).unwrap_or_else(|| t("no backup")) };
        let b = gtk::Button::builder().label(d.day().to_string()).css_classes(["cal", state]).tooltip_text(format!("{}: {tip}", ui.day_name(d))).sensitive(pick.is_some()).build();
        if d == today {
            b.add_css_class("today");
        }
        if let Some(l) = pick {
            let go = on(&weak, move |ui| ui.show_entry(&l));
            b.connect_clicked(move |_| go());
        }
        grid.attach(&b, (i % 7) as i32, 1 + (i / 7) as i32, 1, 1);
    }
}

pub fn entry_page(ui: &Rc<Ui>, l: &LogEntry) -> adw::NavigationPage {
    let b = vbox(12);
    margins(&b, 20, 4);
    let stage = Stage::new();
    stage.set_mood(if saved(l) && l.outcome != Outcome::Hint { Mood::Good } else { Mood::Bad });
    let texts = vbox(2);
    margins(&texts, 24, 20);
    texts.set_margin_bottom(20);
    let (head, sub) = ui.entry_head(l);
    let (h, s) = (wrapped(&["big"]), wrapped(&["soft"]));
    h.set_text(&head);
    s.set_text(&sub);
    texts.append(&h);
    texts.append(&s);
    stage.root.append(&texts);
    b.append(&stage.root);
    if l.items.is_empty() {
        let e = wrapped(&["dim-label"]);
        e.set_xalign(0.5);
        e.set_vexpand(true);
        e.set_text(&ui.entry_text(l));
        b.append(&e);
    } else {
        let mut items: Vec<&LogItem> = l.items.iter().collect();
        items.sort_by_key(|i| i.op != Op::Skipped);
        let rows = Rows::new(|| {});
        rows.set(
            items
                .into_iter()
                .map(|i| {
                    let (up, name) = i.file.rsplit_once('/').unwrap_or(("", &i.file));
                    let folder = ui.name(&i.folder);
                    let kind = match i.op {
                        Op::Skipped => "warn",
                        Op::Changed | Op::Repaired => "changed",
                        Op::Deleted | Op::Purged => "deleted",
                        _ => "new",
                    };
                    Rc::new(Row { title: name.into(), subtitle: if up.is_empty() { folder } else { format!("{folder}/{up}") }, chip: Some((text::item(i), kind)), size: text::size(i.size), ..Default::default() })
                })
                .collect(),
        );
        if !l.missing_folders.is_empty() || l.error.is_some() {
            let e = wrapped(&["warning"]);
            e.set_text(&ui.entry_text(l));
            b.append(&e);
        }
        b.append(&rows.root);
    }
    page("entry", &ui.span(l), &b).0
}
