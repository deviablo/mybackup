//! Long lists of files. Only the visible rows exist as widgets, so ten thousand photos are no problem.

use super::widgets::{chip, hbox, line, vbox};
use adw::prelude::*;
use gtk::{gio, glib, Align};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Default)]
pub struct Row {
    pub folder: bool,
    pub title: String,
    pub subtitle: String,
    /// Looked up when the row appears: text and whether it is a warning.
    pub note: Option<Box<dyn Fn() -> (String, bool)>>,
    pub chip: Option<(String, &'static str)>,
    pub size: String,
    pub date: String,
    pub on: Option<Rc<Cell<bool>>>,
    pub open: Option<Rc<dyn Fn()>>,
    /// A button at the end of the row: symbol, what it does.
    pub button: Option<(&'static str, String, Rc<dyn Fn()>)>,
}

struct Widgets {
    check: gtk::CheckButton,
    icon: gtk::Image,
    title: gtk::Label,
    subtitle: gtk::Label,
    note: gtk::Label,
    chips: gtk::Box,
    size: gtk::Label,
    date: gtk::Label,
    button: gtk::Button,
    next: gtk::Image,
    row: RefCell<Option<Rc<Row>>>,
}

pub struct Rows {
    pub root: gtk::ScrolledWindow,
    store: gio::ListStore,
    shown: Rc<RefCell<HashMap<gtk::ListItem, Rc<Widgets>>>>,
    rows: RefCell<Vec<Rc<Row>>>,
}

impl Rows {
    /// `ticked` is called whenever a row was ticked or not any more.
    pub fn new(ticked: impl Fn() + 'static) -> Self {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let shown: Rc<RefCell<HashMap<gtk::ListItem, Rc<Widgets>>>> = Default::default();
        let factory = gtk::SignalListItemFactory::new();
        let ticked = Rc::new(ticked);
        let all = shown.clone();
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let w = Rc::new(Widgets {
                check: gtk::CheckButton::builder().valign(Align::Center).build(),
                icon: gtk::Image::from_icon_name("folder-symbolic"),
                title: line("", &[]),
                subtitle: line("", &["caption", "dim-label"]),
                note: gtk::Label::new(None),
                chips: hbox(6),
                size: gtk::Label::builder().xalign(1.0).css_classes(["dim-label", "numeric"]).width_chars(8).build(),
                date: gtk::Label::builder().xalign(1.0).css_classes(["dim-label", "numeric"]).width_chars(9).build(),
                button: gtk::Button::builder().css_classes(["flat", "circular"]).valign(Align::Center).build(),
                next: gtk::Image::from_icon_name("go-next-symbolic"),
                row: RefCell::new(None),
            });
            let b = hbox(12);
            b.set_height_request(40);
            let names = vbox(1);
            names.set_hexpand(true);
            names.set_valign(Align::Center);
            names.append(&w.title);
            names.append(&w.subtitle);
            for x in [w.check.upcast_ref::<gtk::Widget>(), w.icon.upcast_ref(), names.upcast_ref(), w.note.upcast_ref(), w.chips.upcast_ref(), w.size.upcast_ref(), w.date.upcast_ref(), w.button.upcast_ref(), w.next.upcast_ref()] {
                b.append(x);
            }
            let (x, tell) = (Rc::downgrade(&w), ticked.clone());
            w.check.connect_toggled(move |c| {
                let Some(row) = x.upgrade().and_then(|w| w.row.borrow().clone()) else { return };
                if row.on.as_ref().is_some_and(|on| on.replace(c.is_active()) != c.is_active()) {
                    tell();
                }
            });
            let x = Rc::downgrade(&w);
            w.button.connect_clicked(move |_| {
                if let Some((_, _, f)) = x.upgrade().and_then(|w| w.row.borrow().clone()).as_ref().and_then(|r| r.button.as_ref()) {
                    f()
                }
            });
            item.set_child(Some(&b));
            all.borrow_mut().insert(item.clone(), w);
        });
        let all = shown.clone();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(w) = all.borrow().get(item).cloned() else { return };
            let row = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap().borrow::<Rc<Row>>().clone();
            w.row.replace(None);
            w.check.set_visible(row.on.is_some());
            w.check.set_active(row.on.as_ref().is_some_and(|o| o.get()));
            w.check.update_property(&[gtk::accessible::Property::Label(&row.title)]);
            w.icon.set_visible(row.folder);
            w.next.set_visible(row.folder);
            w.title.set_text(&row.title);
            w.title.set_tooltip_text(Some(&row.title));
            w.subtitle.set_text(&row.subtitle);
            w.subtitle.set_visible(!row.subtitle.is_empty());
            let (note, warn) = row.note.as_ref().map(|n| n()).unwrap_or_default();
            w.note.set_text(&note);
            w.note.set_visible(!note.is_empty());
            w.note.set_css_classes(&["caption", if warn { "warning" } else { "dim-label" }]);
            super::widgets::clear(&w.chips);
            if let Some((text, kind)) = &row.chip {
                w.chips.append(&chip(text, kind));
            }
            w.chips.set_visible(row.chip.is_some());
            w.size.set_text(&row.size);
            w.size.set_visible(!row.size.is_empty());
            w.date.set_text(&row.date);
            w.date.set_visible(!row.date.is_empty());
            w.button.set_visible(row.button.is_some());
            if let Some((icon, what, _)) = &row.button {
                w.button.set_icon_name(icon);
                w.button.set_tooltip_text(Some(what));
            }
            w.row.replace(Some(row));
        });
        let all = shown.clone();
        factory.connect_teardown(move |_, item| {
            all.borrow_mut().remove(item.downcast_ref::<gtk::ListItem>().unwrap());
        });
        let view = gtk::ListView::builder().model(&gtk::NoSelection::new(Some(store.clone()))).factory(&factory).single_click_activate(true).show_separators(true).css_classes(["files"]).build();
        let all = shown.clone();
        view.connect_activate(move |v, at| {
            let Some(row) = v.model().and_then(|m| m.item(at)).and_downcast::<glib::BoxedAnyObject>().map(|b| b.borrow::<Rc<Row>>().clone()) else { return };
            if let Some(f) = &row.open {
                f();
                return;
            }
            let widgets = all.borrow().values().find(|w| w.row.borrow().as_ref().is_some_and(|r| Rc::ptr_eq(r, &row))).cloned();
            if let Some(w) = widgets.filter(|_| row.on.is_some()) {
                w.check.set_active(!w.check.is_active());
            }
        });
        let root = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).css_classes(["card"]).overflow(gtk::Overflow::Hidden).child(&view).build();
        Self { root, store, shown, rows: Default::default() }
    }

    pub fn set(&self, rows: Vec<Rc<Row>>) {
        let items: Vec<glib::BoxedAnyObject> = rows.iter().map(|r| glib::BoxedAnyObject::new(r.clone())).collect();
        self.rows.replace(rows);
        self.store.splice(0, self.store.n_items(), &items);
    }

    /// Shows the ticks again after they were changed from outside.
    pub fn show_ticks(&self) {
        let all: Vec<Rc<Widgets>> = self.shown.borrow().values().cloned().collect();
        for w in all {
            let on = w.row.borrow().as_ref().and_then(|r| r.on.clone());
            if let Some(on) = on {
                w.check.set_active(on.get());
            }
        }
    }
}
