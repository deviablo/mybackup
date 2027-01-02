//! Start after signing in, with a file in `~/.config/autostart` as all Linux desktops understand it.

use crate::APP_ID;
use std::path::{Path, PathBuf};

pub const ARGUMENT: &str = "--background";

fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("autostart").join(format!("{APP_ID}.desktop"))
}

/// Settings of the desktop switch an entry off instead of deleting it.
fn is_off(text: &str) -> bool {
    text.lines().filter_map(|l| l.split_once('=')).any(|(k, v)| matches!((k.trim(), v.trim()), ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false")))
}

fn entry(program: &Path) -> String {
    // Spaces and the like need quotes, and a percent sign has a meaning of its own.
    let program = program.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('`', "\\`").replace('$', "\\$").replace('%', "%%");
    format!("[Desktop Entry]\nType=Application\nName=My Backup\nExec=\"{program}\" {ARGUMENT}\nIcon={APP_ID}\nX-GNOME-Autostart-enabled=true\n")
}

/// False if the user switched it off. `force` switches it on again.
pub fn enable(force: bool) -> bool {
    let path = path();
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    if is_off(&old) && !force {
        return false;
    }
    let Ok(program) = std::env::current_exe() else { return true };
    let new = entry(&program);
    if old != new {
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let _ = std::fs::write(&path, new);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switched_off_is_respected() {
        let on = entry(Path::new("/opt/My \"Backup\"/50%"));
        assert!(on.contains("Exec=\"/opt/My \\\"Backup\\\"/50%%\" --background"));
        assert!(!is_off(&on));
        assert!(is_off(&on.replace("enabled=true", "enabled=false")));
        assert!(is_off(&format!("{on}Hidden=true\n")));
    }
}
