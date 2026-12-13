//! What the tests share: a directory of their own, and a record cross-seed wrote.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The record the pinned cross-seed wrote while running: the database, its write-ahead
/// log and its shared memory, copied while the container was paused.
const RUNNING: [&str; 3] = ["cross-seed.db", "cross-seed.db-shm", "cross-seed.db-wal"];

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A directory of its own, removed when dropped.
pub struct Directory(pub PathBuf);

impl Directory {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cross-seed-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        let _ = std::fs::create_dir_all(&path);
        Self(path)
    }

    /// The directory holding the record the pinned cross-seed wrote, and a connection to
    /// write it as cross-seed goes on to, where it opened.
    pub fn running(name: &str) -> (Self, Option<rusqlite::Connection>) {
        let directory = Self::new(name);
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/record/running");
        for file in RUNNING {
            let _ = std::fs::copy(fixtures.join(file), directory.0.join(file));
        }
        let written = rusqlite::Connection::open(directory.0.join(RUNNING[0])).ok();
        (directory, written)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run `statements` on the record `written`, as cross-seed would.
pub fn seeded(written: Option<&rusqlite::Connection>, statements: &str) {
    assert!(
        written.is_some_and(|written| written.execute_batch(statements).is_ok()),
        "{statements}"
    );
}
