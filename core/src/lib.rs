//! The part of the app that works on files: comparing, copying, restoring, scheduling.
//! It knows no user interface. The layout of a backup is the same as in the Windows version.

pub mod copy;
pub mod engine;
pub mod linux;
pub mod models;
pub mod names;
pub mod paths;
pub mod restore;
pub mod scan;
pub mod schedule;
pub mod service;
pub mod set;
pub mod words;

pub use models::*;
pub use paths::{DriveEntry, DriveKind, Pc};
pub use service::BackupService;
pub use set::{BackupSet, DeletedFile};

/// Set from the user interface to stop work in the background.
pub type Cancel = std::sync::Arc<std::sync::atomic::AtomicBool>;

pub fn cancelled(c: &Cancel) -> bool {
    c.load(std::sync::atomic::Ordering::Relaxed)
}
