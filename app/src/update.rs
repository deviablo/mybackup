//! Asks GitHub for the newest version. Only on request, and nothing is
//! downloaded or installed.

use std::time::Duration;

pub const PROJECT: &str = env!("CARGO_PKG_REPOSITORY");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The newest version, if it is newer than this one.
pub fn look() -> Result<Option<String>, Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent("MyBackup")
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build()
        .into();
    // This address leads on to the newest release, and that is all it takes.
    let answer = agent.head(format!("{PROJECT}/releases/latest")).call()?;
    let target = answer.headers().get("location").ok_or("GitHub names no release")?.to_str()?;
    let newest = version_in(target).ok_or("GitHub names no version")?;
    let is_newer = numbers(newest) > numbers(VERSION);
    Ok(is_newer.then(|| newest.to_owned()))
}

/// Of an address such as `…/releases/tag/v1.2.0`.
fn version_in(address: &str) -> Option<&str> {
    let (_, version) = address.rsplit_once("/tag/v")?;
    numbers(version).map(|_| version)
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Result<Vec<u32>, _> = version.split('.').map(str::parse).collect();
    parts.ok()?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_version() {
        assert_eq!(version_in("https://github.com/a/b/releases/tag/v1.10.2"), Some("1.10.2"));
        for wrong in ["https://github.com/a/b/releases", "/tag/v", "/tag/v1.2", "/tag/v1.2.x", ""] {
            assert_eq!(version_in(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn compares_numbers_and_not_letters() {
        assert!(numbers("1.10.0") > numbers("1.9.9"));
        assert!(numbers("2.0.0") > numbers("1.99.0"));
        assert!(numbers(VERSION).is_some());
    }
}
