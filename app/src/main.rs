mod art;
mod autostart;
mod demo;
mod l10n;
mod look;
mod net;
mod text;
mod ui;
mod update;

use adw::prelude::*;
use backup_core::models::*;
use backup_core::paths::Pc;
use backup_core::service::{system_clock, BackupService, Notice};
use gtk::{gio, glib};
use l10n::{f, t};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use ui::Ui;

pub const APP_ID: &str = "io.github.deviablo.mybackup";

struct Args {
    background: bool,
    demo: Option<PathBuf>,
    language: Option<String>,
    /// For screenshots: "light" or "dark".
    theme: Option<String>,
}

fn args() -> Args {
    let mut a = Args { background: false, demo: None, language: None, theme: None };
    let mut all = std::env::args().skip(1);
    while let Some(x) = all.next() {
        match x.as_str() {
            autostart::ARGUMENT => a.background = true,
            "--demo" => a.demo = all.next().map(PathBuf::from).and_then(|p| std::path::absolute(p).ok()),
            "--lang" => a.language = all.next(),
            "--light" | "--dark" => a.theme = Some(x[2..].into()),
            "--version" => {
                println!("My Backup {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0)
            }
            _ => {
                eprintln!("my-backup [--background] [--lang en|de|es|fr|it|pt-BR] [--demo FOLDER] [--light|--dark] [--version]");
                std::process::exit(if x == "--help" { 0 } else { 2 })
            }
        }
    }
    a
}

fn main() -> glib::ExitCode {
    let args = Rc::new(args());
    let id = if args.demo.is_some() { format!("{APP_ID}.Demo") } else { APP_ID.to_string() };
    glib::set_prgname(Some(APP_ID));
    let app = adw::Application::builder().application_id(id).build();
    if let Err(e) = app.register(gio::Cancellable::NONE) {
        eprintln!("{e}");
        return glib::ExitCode::FAILURE;
    }
    // It is running already; a second start only shows the window.
    if app.is_remote() && args.background {
        return glib::ExitCode::SUCCESS;
    }
    l10n::start(args.language.as_deref());
    glib::set_application_name(&t("My Backup"));

    let ui: Rc<RefCell<Option<Rc<Ui>>>> = Default::default();
    app.connect_activate(move |app| {
        if let Some(ui) = &*ui.borrow() {
            ui.show();
            return;
        }
        if let Some(new) = begin(app, &args) {
            ui.replace(Some(new));
        }
    });
    app.run_with_args::<&str>(&[])
}

fn begin(app: &adw::Application, args: &Args) -> Option<Rc<Ui>> {
    let (pc, network, data): (Arc<dyn Pc>, Arc<dyn net::Network>, PathBuf) = match &args.demo {
        Some(dir) => (Arc::new(demo::DemoPc(dir.clone())), Arc::new(demo::DemoNetwork::new(dir.clone())), dir.join("Settings")),
        None => (Arc::new(net::DesktopPc), Arc::new(net::HomeNetwork), glib::user_data_dir().join("my-backup")),
    };
    let service = BackupService::new(pc, &data, system_clock());
    // Started by the desktop before the setup was finished: nothing to do yet.
    let (ready, recovering) = (service.config().setup_done, service.config().recovering);
    if args.background && !ready && !recovering {
        return None;
    }
    if let Some(theme) = &args.theme {
        app.style_manager().set_color_scheme(if theme == "dark" { adw::ColorScheme::ForceDark } else { adw::ColorScheme::ForceLight });
    }
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default()?, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let ui = Ui::new(app, service.clone(), network, args.demo.is_some());
    look::keep_readable(&ui.window, &app.style_manager());
    // Stays alive when the window is closed.
    let hold = RefCell::new(Some(app.hold()));

    keep_awake(app, &ui);
    {
        let (app, ui) = (app.clone(), ui.clone());
        service.on_notice(move |n, log| notify(&app, &ui, n, log));
    }
    actions(app, &ui, hold);

    if !args.background || recovering {
        ui.show();
    }
    watch_drives(&ui);
    let background = args.background;
    let u = ui.clone();
    glib::spawn_future_local(async move {
        u.start().await;
        // Leave the PC some air right after signing in.
        if background {
            glib::timeout_future(Duration::from_secs(45)).await;
        }
        loop {
            u.s.tick(false).await;
            glib::timeout_future(Duration::from_secs(20)).await;
        }
    });
    Some(ui)
}

/// What keeps the PC from going to sleep.
enum Awake {
    /// The desktop does it.
    Desktop(u32),
    /// Not every desktop offers that, so systemd does it. Ends by itself if the app is gone.
    Systemd(std::process::Child),
    /// Neither works. An interrupted backup continues later.
    Nobody,
}

fn keep_awake(app: &adw::Application, ui: &Rc<Ui>) {
    let (app, s, awake) = (app.clone(), Rc::downgrade(&ui.s), RefCell::new(None));
    let window = ui.window.clone();
    ui.s.on_changed(move || {
        let Some(s) = s.upgrade() else { return };
        let needed = s.running() || s.busy();
        let mut awake = awake.borrow_mut();
        if needed && awake.is_none() {
            let why = t("Backing up");
            *awake = Some(match app.inhibit(Some(&window), gtk::ApplicationInhibitFlags::SUSPEND, Some(&why)) {
                0 => {
                    // `cat` waits until its input is closed.
                    let mut c = std::process::Command::new("systemd-inhibit");
                    c.args(["--what=sleep", "--who=My Backup", &format!("--why={why}"), "cat"]).stdin(std::process::Stdio::piped());
                    c.spawn().map_or(Awake::Nobody, Awake::Systemd)
                }
                cookie => Awake::Desktop(cookie),
            });
        } else if !needed {
            match awake.take() {
                Some(Awake::Desktop(cookie)) => app.uninhibit(cookie),
                Some(Awake::Systemd(mut c)) => {
                    // Closes the input first.
                    let _ = c.wait();
                }
                _ => {}
            }
        }
    });
}

/// Ends the app. A running backup stops cleanly first.
fn end(app: &adw::Application, ui: &Rc<Ui>) {
    ui.s.shutdown();
    let (app, ui) = (app.clone(), ui.clone());
    glib::spawn_future_local(async move {
        for _ in 0..100 {
            if !ui.s.running() && !ui.s.busy() {
                break;
            }
            glib::timeout_future(Duration::from_millis(50)).await;
        }
        app.quit();
    });
}

fn actions(app: &adw::Application, ui: &Rc<Ui>, hold: RefCell<Option<gio::ApplicationHoldGuard>>) {
    let add = |name: &str, run: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| run());
        app.add_action(&a);
    };
    let hold = Rc::new(hold);
    {
        let ui = ui.clone();
        add("show", Box::new(move || ui.show()));
    }
    {
        let ui = ui.clone();
        add("about", Box::new(move || ui.about()));
    }
    {
        let ui = ui.clone();
        add("run", Box::new(move || ui.run_now()));
    }
    {
        let ui = ui.clone();
        add("close", Box::new(move || ui.window.close()));
    }
    {
        let (app, ui, hold) = (app.clone(), ui.clone(), hold.clone());
        add("quit", Box::new(move || {
            let (app, ui, hold) = (app.clone(), ui.clone(), hold.clone());
            glib::spawn_future_local(async move {
                if !ui.s.config().setup_done || ui.confirm_quit().await {
                    hold.take();
                    end(&app, &ui);
                }
            });
        }));
    }
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("app.close", &["<Control>w"]);
    // Without a finished setup there is nothing to do in the background.
    let (a, u) = (app.clone(), ui.clone());
    ui.window.connect_close_request(move |w| {
        if !u.s.config().setup_done {
            end(&a, &u);
            return glib::Propagation::Proceed;
        }
        w.set_visible(false);
        if !u.s.edit(|c| std::mem::replace(&mut c.background_hint_shown, true)) {
            u.s.save();
            send(&a, "background", &t("My Backup keeps running in the background"), &t("Simply open the app again to see it."));
        }
        glib::Propagation::Stop
    });
    // The session ends or the package is being updated.
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let (a, u) = (app.clone(), ui.clone());
        glib_unix::unix_signal_add_local(signal, move || {
            end(&a, &u);
            glib::ControlFlow::Continue
        });
    }
    let (a, u) = (app.clone(), ui.clone());
    app.connect_query_end(move |_| {
        let _ = &a;
        u.s.shutdown();
    });
}

/// Drives report several events in a row and need a moment before they can be read.
fn watch_drives(ui: &Rc<Ui>) {
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Default::default();
    let weak = Rc::downgrade(ui);
    let changed = Rc::new(move || {
        if let Some(t) = timer.take() {
            t.remove();
        }
        let (weak, mine) = (weak.clone(), timer.clone());
        let id = glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            mine.take();
            if let Some(ui) = weak.upgrade() {
                glib::spawn_future_local(async move { ui.drives_changed().await });
            }
        });
        timer.replace(Some(id));
    });
    let m = gio::VolumeMonitor::get();
    macro_rules! on { ($($signal:ident),*) => { $( let c = changed.clone(); m.$signal(move |_, _| c()); )* } }
    on!(connect_mount_added, connect_mount_removed, connect_volume_added, connect_volume_removed, connect_drive_connected, connect_drive_disconnected);
    let (c, s) = (changed.clone(), ui.s.clone());
    gio::NetworkMonitor::default().connect_network_changed(move |_, _| {
        if s.net_target().is_some() {
            c();
        }
    });
    // Waking up from standby.
    let u = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let Ok(bus) = gio::bus_get_future(gio::BusType::System).await else { return };
        let c = changed.clone();
        #[allow(deprecated)]
        bus.signal_subscribe(Some("org.freedesktop.login1"), Some("org.freedesktop.login1.Manager"), Some("PrepareForSleep"), Some("/org/freedesktop/login1"), None, gio::DBusSignalFlags::NONE, move |_, _, _, _, _, v| {
            if v.child_value(0).get::<bool>() == Some(false) {
                c();
            }
        });
        if let Some(ui) = u.upgrade() {
            ui.keep(Box::new((m, bus)));
        }
    });
}

fn send(app: &adw::Application, id: &str, title: &str, body: &str) {
    let n = gio::Notification::new(title);
    n.set_body(Some(body));
    n.set_default_action("app.show");
    app.send_notification(Some(id), &n);
}

fn notify(app: &adw::Application, ui: &Rc<Ui>, n: Notice, log: &LogEntry) {
    let s = &ui.s;
    let drive = s.config().drive_name.clone();
    let far = s.net_target().map(|n| n.name);
    let last = || f("Last backup: {0}. Click here to back up again.", &[&text::when(log.at, s.now())]);
    let (title, body) = match n {
        Notice::DriveMissing if s.empty_drive().is_some() => (t("Backup not found"), f("The “Backup” folder is missing on {0}", &[&drive])),
        Notice::DriveMissing => match &far {
            Some(n) => (f("{0} not reachable", &[n]), t("That is normal while you are away. The backup catches up at home.")),
            None => (t("Drive is missing"), f("Connect {0}. The backup will then catch up.", &[&drive])),
        },
        Notice::Interrupted => (t("Backup interrupted"), if far.is_some() { t("It continues automatically at home.") } else { t("It continues automatically when you connect the drive.") }),
        Notice::Full => (f("Not enough space on {0}", &[&drive]), t("Your existing backup is unchanged.")),
        Notice::Hint => (t("Backup with notes"), ui.hero().sub),
        Notice::Back => (match &far { Some(n) => f("{0} is back", &[n]), None => f("{0} is connected", &[&drive]) }, last()),
        Notice::Reminder => (t("Time for a backup"), last()),
        Notice::FirstDone if log.new == 0 => (t("Backup finished"), t("There were no files to back up yet.")),
        Notice::FirstDone if s.config().manual => (t("Backup finished"), f("{0} backed up. You start the next backup yourself.", &[&text::files(log.new)])),
        Notice::FirstDone => (t("Backup finished"), f("{0} backed up. From now on everything runs by itself.", &[&text::files(log.new)])),
        Notice::Error => (t("Backup failed"), t("The app will try again shortly.")),
    };
    send(app, "backup", &title, &body);
}
