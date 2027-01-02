//! The few texts of the core that people see. The app plugs in its translation.

use std::sync::RwLock;

type Translate = fn(&str) -> String;
static TRANSLATE: RwLock<Option<Translate>> = RwLock::new(None);
static GERMAN: RwLock<bool> = RwLock::new(false);

pub fn set(translate: Translate, german: bool) {
    *TRANSLATE.write().unwrap() = Some(translate);
    *GERMAN.write().unwrap() = german;
}

/// Decides how the folders inside a new backup are named: `Dateien` or `Files`.
pub fn german() -> bool {
    *GERMAN.read().unwrap()
}

pub(crate) fn t(english: &str) -> String {
    match *TRANSLATE.read().unwrap() {
        Some(f) => f(english),
        None => english.to_string(),
    }
}

/// Says what went wrong. The system itself only speaks the languages that are installed, often just English.
pub fn error(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => t("Drive is full"),
        Some(libc::EACCES | libc::EPERM) => t("No permission"),
        Some(libc::EROFS) => t("Read-only"),
        Some(libc::ENOENT) => t("Not found"),
        Some(libc::EIO | libc::ENODEV | libc::ENXIO | libc::ENOTCONN | libc::ETIMEDOUT | libc::EHOSTDOWN | libc::EHOSTUNREACH | libc::ESTALE) => t("The drive does not respond"),
        Some(n) => t("System error {0}").replace("{0}", &n.to_string()),
        // Made by the app and translated already.
        None => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn errors_are_said_in_own_words() {
        for (code, text) in [(libc::EACCES, "No permission"), (libc::ENOSPC, "Drive is full"), (libc::EIO, "The drive does not respond"), (libc::EINVAL, "System error 22")] {
            assert_eq!(error(&Error::from_raw_os_error(code)), text);
        }
        assert_eq!(error(&Error::new(ErrorKind::Other, "as it is")), "as it is");
    }
}
