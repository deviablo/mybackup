//! The pictures of the app: folders as sheets of glass above a drive, seen from the same angle everywhere.
//! They are painted once and then only moved by the graphics card.

use gtk::cairo::{self, Context, Format, ImageSurface, LineCap, LineJoin, LinearGradient, Matrix};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood { #[default] Good, Working, Returning, Bad, Missing, Away }

impl Mood {
    pub fn tone(self) -> u32 {
        match self {
            Mood::Good => 0x5DF2B0,
            Mood::Working | Mood::Returning => 0x6FDCFF,
            Mood::Away => 0x9FC3EE,
            _ => 0xFFB27A,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Symbol { Desktop, Documents, Pictures, Videos, Music, Home, Folder }

/// Symbol, dark and light colour of a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Look {
    pub symbol: Symbol,
    pub dark: u32,
    pub tint: u32,
}

pub fn look(known: Option<&str>) -> Look {
    use backup_core::models::known as k;
    let (symbol, dark, tint) = match known {
        Some(k::DESKTOP) => (Symbol::Desktop, 0x2B83D6, 0x5AB4FF),
        Some(k::DOCUMENTS) => (Symbol::Documents, 0x418FB0, 0x8FDCFF),
        Some(k::PICTURES) => (Symbol::Pictures, 0x239A8F, 0x4FD3C4),
        Some(k::VIDEOS) => (Symbol::Videos, 0x8159C9, 0xB494FF),
        Some(k::MUSIC) => (Symbol::Music, 0xDD6640, 0xFF9F6B),
        Some(k::REST) => (Symbol::Home, 0x667B8F, 0xB4C6DC),
        _ => (Symbol::Folder, 0xD99512, 0xFFD15C),
    };
    Look { symbol, dark, tint }
}

pub fn color(cr: &Context, rgb: u32, alpha: f64) {
    cr.set_source_rgba((rgb >> 16 & 255) as f64 / 255.0, (rgb >> 8 & 255) as f64 / 255.0, (rgb & 255) as f64 / 255.0, alpha);
}

fn slope(from: (u32, f64), to: (u32, f64)) -> LinearGradient {
    let g = LinearGradient::new(0.0, 0.0, 128.0, 128.0);
    for (at, (c, a)) in [(0.0, from), (1.0, to)] {
        g.add_color_stop_rgba(at, (c >> 16 & 255) as f64 / 255.0, (c >> 8 & 255) as f64 / 255.0, (c & 255) as f64 / 255.0, a);
    }
    g
}

fn plate(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

/// Draws on a square of 128 units that lies flat at the height `y`.
fn at(cr: &Context, y: f64, draw: impl FnOnce(&Context)) {
    cr.save().unwrap();
    cr.transform(Matrix::new(0.866, 0.5, -0.866, 0.5, 160.0, y));
    draw(cr);
    cr.restore().unwrap();
}

fn fill(cr: &Context) {
    cr.fill().unwrap();
}
fn stroke(cr: &Context, width: f64) {
    // Pointed joins would stick out where an arc meets a line in the slanted view.
    cr.set_line_join(LineJoin::Round);
    cr.set_line_width(width);
    cr.stroke().unwrap();
}

/// White lines in a box of 20 units.
fn symbol(cr: &Context, s: Symbol, x: f64, y: f64, zoom: f64) {
    cr.save().unwrap();
    cr.translate(x, y);
    cr.scale(zoom, zoom);
    color(cr, 0xFFFFFF, 1.0);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    let path = |points: &[(f64, f64)]| {
        cr.new_sub_path();
        points.iter().for_each(|p| cr.line_to(p.0, p.1));
    };
    match s {
        Symbol::Desktop => {
            plate(cr, 1.5, 3.0, 17.0, 11.0, 1.6);
            path(&[(10.0, 14.0), (10.0, 17.3)]);
            path(&[(6.0, 17.3), (14.0, 17.3)]);
        }
        Symbol::Documents => {
            path(&[(11.5, 1.8), (4.5, 1.8), (4.5, 18.2), (15.8, 18.2), (15.8, 6.0), (11.5, 1.8), (11.5, 6.0), (15.8, 6.0)]);
            path(&[(7.5, 10.0), (12.8, 10.0)]);
            path(&[(7.5, 13.5), (12.8, 13.5)]);
        }
        Symbol::Pictures => {
            plate(cr, 1.8, 3.2, 16.4, 13.6, 1.8);
            path(&[(2.4, 14.8), (7.4, 9.4), (11.0, 13.2), (13.2, 11.0), (17.6, 15.2)]);
            cr.new_sub_path();
            cr.arc(13.3, 7.2, 1.3, 0.0, TAU);
        }
        Symbol::Videos => {
            plate(cr, 1.5, 5.0, 11.5, 10.0, 1.8);
            path(&[(13.0, 9.0), (18.3, 6.2), (18.3, 13.8), (13.0, 11.0)]);
        }
        Symbol::Music => {
            cr.new_sub_path();
            cr.arc(4.9, 15.4, 2.4, 0.0, TAU);
            cr.new_sub_path();
            cr.arc(14.9, 13.4, 2.4, 0.0, TAU);
            path(&[(7.3, 15.4), (7.3, 4.6), (17.3, 2.6), (17.3, 13.4)]);
            path(&[(7.3, 8.2), (17.3, 6.2)]);
        }
        Symbol::Home => {
            path(&[(1.8, 10.2), (10.0, 2.6), (18.2, 10.2)]);
            path(&[(4.3, 8.2), (4.3, 17.4), (15.7, 17.4), (15.7, 8.2)]);
            path(&[(8.0, 17.2), (8.0, 12.2), (12.0, 12.2), (12.0, 17.2)]);
        }
        Symbol::Folder => {
            path(&[(1.8, 16.2), (1.8, 3.8), (7.6, 3.8), (9.6, 6.0), (18.2, 6.0), (18.2, 16.2)]);
            cr.close_path();
        }
    }
    stroke(cr, 1.25);
    cr.restore().unwrap();
}

/// Paints into a picture for the graphics card. `area` is the part of the drawing it shows.
fn texture(area: (f64, f64, f64, f64), zoom: f64, draw: impl FnOnce(&Context)) -> gdk::Texture {
    let (w, h) = ((area.2 * zoom).ceil() as i32, (area.3 * zoom).ceil() as i32);
    let mut s = ImageSurface::create(Format::ARgb32, w, h).unwrap();
    {
        let cr = Context::new(&s).unwrap();
        cr.scale(zoom, zoom);
        cr.translate(-area.0, -area.1);
        draw(&cr);
    }
    s.flush();
    let stride = s.stride() as usize;
    let bytes = glib::Bytes::from(&*s.data().unwrap());
    let format = if cfg!(target_endian = "little") { gdk::MemoryFormat::B8g8r8a8Premultiplied } else { gdk::MemoryFormat::A8r8g8b8Premultiplied };
    gdk::MemoryTexture::new(w, h, format, &bytes, stride).upcast()
}

// ---- Small pictures

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon { Drive, Nas, Stick, Raw, Clock, Folders, Sheet(Look) }

thread_local!(static ICONS: RefCell<HashMap<Icon, gdk::Texture>> = Default::default());

/// A small picture, `height` pixels high.
pub fn icon(kind: Icon, height: i32) -> gtk::Image {
    let p = gtk::Image::builder().pixel_size(height * 198 / 162).valign(gtk::Align::Center).accessible_role(gtk::AccessibleRole::Presentation).build();
    set_icon(&p, kind);
    p
}

pub fn set_icon(p: &gtk::Image, kind: Icon) {
    let t = ICONS.with_borrow_mut(|all| all.entry(kind).or_insert_with(|| texture((61.0, 6.0, 198.0, 162.0), 1.6, |cr| small(cr, kind))).clone());
    p.set_paintable(Some(&t));
}

fn metal(cr: &Context) {
    plate(cr, 0.0, 0.0, 128.0, 128.0, 26.0);
    cr.set_source(slope((0xFFFFFF, 1.0), (0xC2D5EC, 1.0))).unwrap();
    fill(cr);
    plate(cr, 2.0, 2.0, 124.0, 124.0, 24.0);
    color(cr, 0x8FABCD, 1.0);
    stroke(cr, 3.5);
}

fn small(cr: &Context, kind: Icon) {
    let full = |c: u32, a: f64| {
        plate(cr, 0.0, 0.0, 128.0, 128.0, 26.0);
        color(cr, c, a);
        fill(cr);
    };
    let edge = || {
        plate(cr, 2.0, 2.0, 124.0, 124.0, 24.0);
        color(cr, 0xFFFFFF, 0.85);
        stroke(cr, 4.0);
    };
    let glass = || {
        plate(cr, 0.0, 0.0, 128.0, 128.0, 26.0);
        cr.set_source(slope((0xFFFFFF, 0.45), (0xFFFFFF, 0.0))).unwrap();
        fill(cr);
        edge();
    };
    let body = |top: i32, bottom: i32| {
        let mut y = bottom;
        while y > top {
            at(cr, y as f64, |_| full(if y == bottom { 0x5F7EA6 } else { 0x86A4C9 }, 1.0));
            y -= 4;
        }
    };
    let face = |top: i32, light: u32| {
        at(cr, top as f64, |cr| {
            metal(cr);
            plate(cr, 20.0, 96.0, 44.0, 9.0, 4.5);
            color(cr, 0x8FA9C8, 1.0);
            fill(cr);
            cr.arc(102.0, 100.0, 9.0, 0.0, TAU);
            color(cr, light, 1.0);
            fill(cr);
        })
    };
    match kind {
        Icon::Sheet(l) => {
            at(cr, 46.0, |_| full(l.dark, 0.42));
            at(cr, 23.0, |_| full(l.dark, 0.75));
            at(cr, 0.0, |cr| {
                full(l.dark, 1.0);
                full(l.tint, 0.55);
                glass();
                symbol(cr, l.symbol, 26.0, 26.0, 3.8);
            });
        }
        Icon::Folders => {
            at(cr, 46.0, |_| {
                full(0x2B83D6, 1.0);
                full(0x5AB4FF, 0.5);
            });
            at(cr, 23.0, |_| {
                full(0x239A8F, 1.0);
                full(0x4FD3C4, 0.6);
                edge();
            });
            at(cr, 0.0, |_| {
                full(0xDD6640, 1.0);
                full(0xFF9F6B, 0.6);
                glass();
            });
        }
        Icon::Clock => {
            for y in (1..=11).rev().map(|i| i * 4) {
                at(cr, y as f64, |cr| {
                    cr.arc(64.0, 64.0, 66.0, 0.0, TAU);
                    color(cr, if y == 44 { 0x5A3F96 } else { 0x8A68CC }, 1.0);
                    fill(cr);
                });
            }
            at(cr, 0.0, |cr| {
                cr.arc(64.0, 64.0, 64.5, 0.0, TAU);
                cr.set_source(slope((0xFFFFFF, 1.0), (0xC2D5EC, 1.0))).unwrap();
                cr.fill_preserve().unwrap();
                color(cr, 0x8A68CC, 1.0);
                stroke(cr, 3.5);
                cr.translate(64.0, 64.0);
                cr.rotate(-PI / 4.0);
                cr.move_to(0.0, -38.0);
                cr.line_to(0.0, 0.0);
                cr.line_to(26.0, 16.0);
                cr.set_line_cap(LineCap::Round);
                cr.set_line_join(LineJoin::Round);
                color(cr, 0x6D43AD, 1.0);
                stroke(cr, 11.0);
            });
        }
        Icon::Stick => {
            cr.save().unwrap();
            cr.transform(Matrix::new(-1.0, 0.0, 0.0, 1.0, 320.0, 0.0));
            let part = |x, y, w, h, r, c| {
                plate(cr, x, y, w, h, r);
                color(cr, c, 1.0);
                fill(cr);
            };
            for y in (3..=9).rev().map(|i| i * 4) {
                at(cr, y as f64, |_| {
                    part(94.0, 44.0, 40.0, 40.0, 5.0, 0x8A9BB0);
                    part(-4.0, 30.0, 100.0, 68.0, 22.0, if y == 36 { 0x12655F } else { 0x1F8F86 });
                });
            }
            at(cr, 8.0, |cr| {
                part(94.0, 44.0, 40.0, 40.0, 5.0, 0xDBE4EE);
                part(108.0, 53.0, 10.0, 8.0, 0.5, 0x8A9BB0);
                part(108.0, 67.0, 10.0, 8.0, 0.5, 0x8A9BB0);
                part(-4.0, 30.0, 100.0, 68.0, 22.0, 0x4FD3C4);
                plate(cr, -2.0, 32.0, 96.0, 64.0, 20.0);
                cr.set_source(slope((0xFFFFFF, 0.45), (0xFFFFFF, 0.0))).unwrap();
                cr.fill_preserve().unwrap();
                color(cr, 0xFFFFFF, 0.85);
                stroke(cr, 4.0);
                cr.arc(20.0, 64.0, 8.0, 0.0, TAU);
                fill(cr);
            });
            cr.restore().unwrap();
        }
        Icon::Nas => {
            body(26, 46);
            face(26, 0x22C777);
            body(0, 18);
            face(0, 0x22C777);
        }
        Icon::Raw => {
            cr.push_group();
            body(0, 44);
            face(0, 0xE8833A);
            cr.pop_group_to_source().unwrap();
            cr.paint_with_alpha(0.55).unwrap();
        }
        Icon::Drive => {
            body(0, 44);
            face(0, 0x22C777);
        }
    }
}

// ---- The big picture

const DRIVE_TOP: f64 = 286.0;
const SHEET: (f64, f64, f64, f64) = (46.0, -3.0, 228.0, 140.0);
const DRIVE: (f64, f64, f64, f64) = (32.0, 282.0, 256.0, 182.0);
const DETAIL: f64 = 2.0;

/// One folder of the user as a sheet of glass.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub id: String,
    pub look: Look,
}

fn draw_sheet(cr: &Context, look: Look, middle: f64, zoom: f64) {
    at(cr, 5.0, |cr| {
        plate(cr, 0.0, 0.0, 128.0, 128.0, 24.0);
        color(cr, 0x041230, 0.26);
        fill(cr);
    });
    at(cr, 0.0, |cr| {
        plate(cr, 0.0, 0.0, 128.0, 128.0, 24.0);
        color(cr, look.tint, 0.8);
        cr.fill_preserve().unwrap();
        cr.set_source(slope((0xFFFFFF, 0.38), (0xFFFFFF, 0.0))).unwrap();
        fill(cr);
        plate(cr, 0.75, 0.75, 126.5, 126.5, 23.25);
        color(cr, 0xFFFFFF, 0.7);
        stroke(cr, 1.5);
        symbol(cr, look.symbol, middle - 10.0 * zoom, middle - 10.0 * zoom, zoom);
    });
}

fn draw_drive(cr: &Context, mood: Mood) {
    at(cr, 322.0, |cr| {
        plate(cr, -8.0, -8.0, 144.0, 144.0, 30.0);
        color(cr, 0x020A1C, 0.35);
        fill(cr);
    });
    let mut y = 304.0;
    while y > DRIVE_TOP {
        at(cr, y, |cr| {
            plate(cr, 0.0, 0.0, 128.0, 128.0, 24.0);
            color(cr, if y == 304.0 { 0x5F7EA6 } else if y > 298.0 { 0x6D8CB4 } else { 0x86A4C9 }, 1.0);
            fill(cr);
        });
        y -= 2.0;
    }
    at(cr, DRIVE_TOP, |cr| {
        plate(cr, 0.0, 0.0, 128.0, 128.0, 24.0);
        cr.set_source(slope((0xFFFFFF, 1.0), (0xBCD0E8, 1.0))).unwrap();
        fill(cr);
        plate(cr, 1.0, 1.0, 126.0, 126.0, 23.0);
        color(cr, 0xFFFFFF, 0.9);
        stroke(cr, 1.5);
        plate(cr, 20.0, 102.0, 44.0, 6.0, 3.0);
        color(cr, 0x8FA9C8, 1.0);
        fill(cr);
        for (r, a) in [(5.0, 1.0), (11.0, 0.25)] {
            cr.arc(103.0, 105.0, r, 0.0, TAU);
            color(cr, mood.tone(), a);
            fill(cr);
        }
    });
}

struct Sheet {
    layer: Layer,
    texture: gdk::Texture,
    /// Where it lies and where it glides to.
    y: f64,
    goal: f64,
    alpha: f64,
    kind: (i32, i32),
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Art {
        pub mood: Cell<Mood>,
        pub single: Cell<bool>,
        pub(super) sheets: RefCell<Vec<Sheet>>,
        pub drive: RefCell<Option<gdk::Texture>>,
        pub drive_alpha: Cell<f64>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
        pub clock: Cell<f64>,
        pub last: Cell<i64>,
        pub window: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Art {
        const NAME: &'static str = "MyBackupArt";
        type Type = super::Art;
        type ParentType = gtk::Widget;
        fn class_init(c: &mut Self::Class) {
            c.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for Art {
        fn constructed(&self) {
            self.parent_constructed();
            self.drive_alpha.set(1.0);
            self.obj().set_can_target(false);
        }
    }

    impl WidgetImpl for Art {
        fn measure(&self, o: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let h = if self.single.get() { 246 } else { 352 };
            let n = if o == gtk::Orientation::Horizontal { h * 264 / if self.single.get() { 246 } else { 400 } } else { h };
            (n / 2, n, -1, -1)
        }
        fn map(&self) {
            self.parent_map();
            if let Some(w) = self.obj().root().and_downcast::<gtk::Window>() {
                let me = self.obj().downgrade();
                let id = w.connect_is_active_notify(move |_| {
                    if let Some(m) = me.upgrade() {
                        m.update_motion()
                    }
                });
                self.window.replace(Some((w, id)));
            }
            self.obj().update_motion();
        }
        fn unmap(&self) {
            if let Some((w, id)) = self.window.take() {
                w.disconnect(id);
            }
            if let Some(t) = self.tick.take() {
                t.remove();
            }
            self.parent_unmap();
        }
        fn snapshot(&self, s: &gtk::Snapshot) {
            let o = self.obj();
            let (high, top) = if self.single.get() { (246.0, 200.0) } else { (400.0, 52.0) };
            let zoom = (o.width() as f64 / 264.0).min(o.height() as f64 / high);
            s.save();
            s.translate(&graphene::Point::new(((o.width() as f64 - 264.0 * zoom) / 2.0) as f32, ((o.height() as f64 - high * zoom) / 2.0) as f32));
            s.scale(zoom as f32, zoom as f32);
            s.translate(&graphene::Point::new(-28.0, -top as f32));
            let put = |t: &gdk::Texture, a: (f64, f64, f64, f64), y: f64, alpha: f64| {
                s.push_opacity(alpha.clamp(0.0, 1.0));
                s.append_scaled_texture(t, gtk::gsk::ScalingFilter::Trilinear, &graphene::Rect::new(a.0 as f32, (a.1 + y) as f32, a.2 as f32, a.3 as f32));
                s.pop();
            };
            if let Some(d) = &*self.drive.borrow() {
                put(d, DRIVE, 0.0, self.drive_alpha.get());
            }
            let sheets = self.sheets.borrow();
            for (i, x) in sheets.iter().enumerate() {
                let (dy, alpha) = o.motion(i, sheets.len(), DRIVE_TOP - 2.0 - x.y);
                put(&x.texture, SHEET, x.y + dy, x.alpha * alpha);
            }
            s.restore();
        }
    }
}

glib::wrapper! {
    /// The drive with one sheet of glass per folder. The sheets float, and sink into the drive during a backup.
    pub struct Art(ObjectSubclass<imp::Art>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Art {
    /// `single` shows only the drive with one sheet, drawn larger.
    pub fn new(single: bool) -> Self {
        let a: Self = glib::Object::new();
        a.imp().single.set(single);
        a.imp().drive.replace(Some(texture(DRIVE, DETAIL, |cr| draw_drive(cr, Mood::Good))));
        if single {
            a.set_layers(&[Layer { id: "one".into(), look: Look { symbol: Symbol::Folder, dark: 0x2B83D6, tint: 0x5AB4FF } }]);
        }
        a
    }

    pub fn set_mood(&self, mood: Mood) {
        let i = self.imp();
        if i.mood.replace(mood) == mood {
            return;
        }
        i.drive.replace(Some(texture(DRIVE, DETAIL, |cr| draw_drive(cr, mood))));
        i.clock.set(0.0);
        self.update_motion();
    }

    pub fn set_layers(&self, layers: &[Layer]) {
        let i = self.imp();
        let single = i.single.get();
        let n = layers.len();
        let step = if n < 2 { 0.0 } else { (146.0 / (n - 1) as f64).min(60.0) };
        let moves = self.is_mapped() && self.may_move();
        let mut old: Vec<Sheet> = i.sheets.take();
        let new = layers.iter().enumerate().map(|(k, l)| {
            let (middle, zoom) = if single { (94.0, 1.8) } else if k == n - 1 { (64.0, 2.1) } else if n > 3 { (105.0, 1.15) } else { (94.0, 1.7) };
            let goal = if single { 214.0 } else { 222.0 - k as f64 * step };
            let kind = (middle as i32, (zoom * 100.0) as i32);
            let before = old.iter().position(|s| s.layer.id == l.id).map(|p| old.remove(p));
            let texture = match &before {
                Some(b) if b.kind == kind && b.layer == *l => b.texture.clone(),
                _ => texture(SHEET, DETAIL, |cr| draw_sheet(cr, l.look, middle, zoom)),
            };
            let (y, alpha) = before.map_or((goal, if moves { 0.0 } else { 1.0 }), |b| if moves { (b.y, b.alpha) } else { (goal, 1.0) });
            Sheet { layer: l.clone(), texture, y, goal, alpha, kind }
        });
        let new = new.collect();
        i.sheets.replace(new);
        self.update_motion();
    }

    fn may_move(&self) -> bool {
        self.settings().is_gtk_enable_animations()
    }

    /// Moves only while somebody looks: an unused window should not cost any power.
    fn update_motion(&self) {
        let i = self.imp();
        let busy = matches!(i.mood.get(), Mood::Working | Mood::Returning);
        let active = i.window.borrow().as_ref().is_some_and(|w| w.0.is_active());
        let gliding = i.sheets.borrow().iter().any(|s| s.y != s.goal || s.alpha < 1.0) || i.drive_alpha.get() != self.drive_goal();
        let wanted = self.is_mapped() && self.may_move() && (busy || active || gliding);
        if !self.may_move() {
            i.sheets.borrow_mut().iter_mut().for_each(|s| (s.y, s.alpha) = (s.goal, 1.0));
            i.drive_alpha.set(self.drive_goal());
        }
        let running = i.tick.borrow().is_some();
        if wanted && !running {
            i.last.set(0);
            let id = self.add_tick_callback(|a, clock| {
                a.step(clock.frame_time());
                glib::ControlFlow::Continue
            });
            i.tick.replace(Some(id));
        } else if !wanted {
            if let Some(t) = i.tick.take() {
                t.remove();
            }
        }
        self.queue_draw();
    }

    fn drive_goal(&self) -> f64 {
        if matches!(self.imp().mood.get(), Mood::Missing | Mood::Away) { 0.2 } else { 1.0 }
    }

    fn step(&self, now: i64) {
        let i = self.imp();
        let last = i.last.get();
        // 30 pictures a second are enough for slow movements.
        if last != 0 && now - last < 30_000 {
            return;
        }
        i.last.set(now);
        let dt = if last == 0 { 0.016 } else { ((now - last) as f64 / 1e6).min(0.1) };
        i.clock.set(i.clock.get() + dt);
        let part = 1.0 - (-dt * 10.0).exp();
        for s in i.sheets.borrow_mut().iter_mut() {
            s.y += (s.goal - s.y) * part;
            if (s.goal - s.y).abs() < 0.2 {
                s.y = s.goal;
            }
            s.alpha = (s.alpha + dt / 0.45).min(1.0);
        }
        let a = i.drive_alpha.get();
        let goal = self.drive_goal();
        i.drive_alpha.set(if (goal - a).abs() < 0.02 { goal } else { a + (goal - a) * part });
        self.queue_draw();
    }

    /// How far a sheet is from its place right now, and how visible it is.
    fn motion(&self, index: usize, count: usize, drop: f64) -> (f64, f64) {
        let i = self.imp();
        if !self.may_move() {
            return (0.0, 1.0);
        }
        let t = i.clock.get();
        let back = match i.mood.get() {
            Mood::Working => false,
            Mood::Returning => true,
            _ => return (-3.5 * (1.0 - ((t + index as f64 * 1.7) / 7.0 * TAU).cos()) * (t / 2.0).min(1.0), 1.0),
        };
        let p = (t / 3.6 + index as f64 / count.max(1) as f64).fract();
        let (mut y, mut a): ([f64; 4], [f64; 4]) = ([-26.0, 0.0, drop, drop + 8.0], [0.0, 1.0, 1.0, 0.0]);
        if back {
            y.reverse();
            a.reverse();
        }
        let times = [0.0, 0.22, 0.78, 1.0];
        let k = if p < 0.22 { 0 } else if p < 0.78 { 1 } else { 2 };
        let x = (p - times[k]) / (times[k + 1] - times[k]);
        let e = if back { 1.0 - (1.0 - x) * (1.0 - x) } else { x * x };
        (y[k] + (y[k + 1] - y[k]) * e, a[k] + (a[k + 1] - a[k]) * e)
    }
}

// ---- Progress

/// Progress ring. The colours are those of the big panel unless `accent` is set.
pub struct Ring {
    pub widget: gtk::DrawingArea,
    state: std::rc::Rc<Cell<(f64, u32)>>,
}

impl Ring {
    pub fn new(size: i32, thick: f64, on_panel: bool) -> Self {
        let state = std::rc::Rc::new(Cell::new((1.0f64, Mood::Good.tone())));
        let widget = gtk::DrawingArea::builder().content_width(size).content_height(size).accessible_role(gtk::AccessibleRole::Presentation).build();
        let s = state.clone();
        widget.set_draw_func(move |w, cr, width, height| {
            let (part, tone) = s.get();
            let m = width.min(height) as f64 / 2.0;
            let r = m - thick / 2.0 - 1.0;
            cr.set_line_width(thick);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.arc(m, m, r, 0.0, TAU);
            if on_panel {
                color(cr, 0xFFFFFF, 0.18);
            } else {
                let c = w.color();
                cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 0.12);
            }
            cr.stroke().unwrap();
            if part > 0.0 {
                cr.arc(m, m, r, -PI / 2.0, -PI / 2.0 + TAU * part.min(1.0));
                color(cr, tone, 1.0);
                cr.stroke().unwrap();
            }
        });
        Self { widget, state }
    }
    pub fn set(&self, part: f64, tone: u32) {
        if self.state.replace((part, tone)) != (part, tone) {
            self.widget.queue_draw();
        }
    }
}
