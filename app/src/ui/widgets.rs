//! Building blocks that several pages share.

use crate::art::{Art, Mood};
use adw::prelude::*;
use gtk::{glib, pango, Align, Orientation};
use std::rc::{Rc, Weak};

use super::Ui;

/// Calls `f` with the window as long as it exists.
pub fn on(weak: &Weak<Ui>, f: impl Fn(&Rc<Ui>) + 'static) -> impl Fn() + 'static {
    let weak = weak.clone();
    move || {
        if let Some(ui) = weak.upgrade() {
            f(&ui)
        }
    }
}

pub fn vbox(space: i32) -> gtk::Box {
    gtk::Box::new(Orientation::Vertical, space)
}
pub fn hbox(space: i32) -> gtk::Box {
    gtk::Box::new(Orientation::Horizontal, space)
}

pub fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().xalign(0.0).css_classes(classes.to_vec()).build()
}
pub fn wrapped(classes: &[&str]) -> gtk::Label {
    let l = label(classes);
    l.set_wrap(true);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    l
}
/// Stays on one line and is cut off if necessary.
pub fn line(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(classes);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_text(text);
    l
}

pub fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

pub fn button(text: &str, classes: &[&str], f: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().label(text).css_classes(classes.to_vec()).build();
    b.connect_clicked(move |_| f());
    b
}

pub fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(child).build()
}

/// The blue panel.
pub struct Stage {
    pub root: gtk::Box,
}
impl Stage {
    pub fn new() -> Self {
        let root = vbox(0);
        root.add_css_class("stage");
        root.set_overflow(gtk::Overflow::Hidden);
        Self { root }
    }
    pub fn set_mood(&self, m: Mood) {
        if matches!(m, Mood::Bad | Mood::Missing) { self.root.add_css_class("bad") } else { self.root.remove_css_class("bad") }
    }
}

/// Content on the left and the blue panel on the right. In a narrow window the panel moves below and loses its picture.
pub struct Split {
    pub root: gtk::Box,
    pub left: gtk::Box,
    pub stage: Stage,
    pub art: Option<Art>,
}
impl Split {
    pub fn new(art: Option<Art>) -> Self {
        let root = hbox(20);
        margins(&root, 20, 4);
        let left = vbox(12);
        left.set_hexpand(true);
        root.append(&left);
        let stage = Stage::new();
        stage.root.set_size_request(320, -1);
        stage.root.set_hexpand(false);
        if let Some(a) = &art {
            a.set_margin_top(20);
            a.set_halign(Align::Center);
            stage.root.append(a);
        }
        root.append(&stage.root);
        Self { root, left, stage, art }
    }
    pub fn foot(&self, space: i32) -> gtk::Box {
        let b = vbox(space);
        b.set_vexpand(true);
        b.set_valign(Align::End);
        margins(&b, 26, 16);
        self.stage.root.append(&b);
        b
    }
    pub fn narrow(&self, b: &adw::Breakpoint) {
        b.add_setter(&self.root, "orientation", Some(&Orientation::Vertical.to_value()));
        b.add_setter(&self.stage.root, "vexpand", Some(&false.to_value()));
        if let Some(a) = &self.art {
            b.add_setter(a, "visible", Some(&false.to_value()));
        }
    }
}

pub fn margins(w: &impl IsA<gtk::Widget>, sides: i32, top: i32) {
    w.set_margin_start(sides);
    w.set_margin_end(sides);
    w.set_margin_bottom(sides);
    w.set_margin_top(top);
}

/// A page with the header bar of the desktop. Its buttons, their order and their side are up to the desktop.
pub fn page(tag: &str, title: &str, child: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar) {
    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(child));
    let p = adw::NavigationPage::builder().tag(tag).title(title).child(&view).build();
    (p, header)
}

pub fn chip(text: &str, kind: &str) -> gtk::Label {
    gtk::Label::builder().label(text).css_classes(["chip", kind]).valign(Align::Center).build()
}

/// Rows with a frame, the way settings look on Linux.
pub fn list() -> gtk::ListBox {
    gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).valign(Align::Start).build()
}

pub fn spawn(f: impl std::future::Future<Output = ()> + 'static) {
    glib::spawn_future_local(f);
}
