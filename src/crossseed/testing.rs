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

/// The metainfo of a torrent named `name` of files of `sizes` on each of `trackers`.
pub fn a_torrent(name: &str, sizes: &[u64], trackers: &[&str]) -> Vec<u8> {
    let text = |said: &str| format!("{}:{said}", said.len());
    let files: String = sizes
        .iter()
        .enumerate()
        .map(|(at, size)| format!("d6:lengthi{size}e4:pathl{}ee", text(&format!("{at}.mkv"))))
        .collect();
    let info = format!(
        "d5:filesl{files}e4:name{}12:piece lengthi16384e6:pieces0:e",
        text(name)
    );
    let named: String = trackers
        .iter()
        .map(|at| format!("l{}e", text(at)))
        .collect();
    let first = trackers.first().map(|at| format!("8:announce{}", text(at)));
    format!(
        "d{}13:announce-listl{named}e4:info{info}e",
        first.unwrap_or_default()
    )
    .into_bytes()
}
