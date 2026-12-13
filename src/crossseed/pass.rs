//! The pass the adapter last started, kept in its configuration directory: when, whether
//! it was a dry run, and when cross-seed's record said the search job ran before it, so
//! the pass has ended once the record says the job ran since.
//!
//! cross-seed writes when the search job ran once the job is done, so a record that moved
//! on from what it held when the pass was started says the pass is over; the adapter then
//! keeps when it first read so.

use std::path::{Path, PathBuf};

use lemonfiber_adapter_kit::shared::{Shared, SharedName, Unshared};
use serde::{Deserialize, Serialize};

/// The file the pass is kept in, in the adapter's configuration directory.
pub const FILE: &str = "pass.json";

/// The mode it is kept with: the adapter's alone.
const KEPT: u32 = 0o600;

/// The pass the adapter last started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    /// When it started, in whole Unix seconds.
    pub started: i64,
    /// Whether it was a dry run, asked of the rehearsal instance.
    pub dry_run: bool,
    /// When the record said the search job last ran as it started, in milliseconds.
    pub before: Option<i64>,
    /// When the adapter first read that it ended, in whole Unix seconds.
    pub ended: Option<i64>,
}

impl Started {
    /// The pass, ended at `now` where the record's last run, `last_run`, moved on from
    /// what it held as the pass started.
    #[must_use]
    pub fn read_against(self, last_run: Option<i64>, now: i64) -> Self {
        if self.ended.is_none() && last_run.is_some() && last_run != self.before {
            Self {
                ended: Some(now),
                ..self
            }
        } else {
            self
        }
    }
}

/// Where the pass is kept.
#[derive(Debug, Clone)]
pub struct Kept {
    directory: PathBuf,
}

impl Kept {
    /// The pass kept in `directory`.
    #[must_use]
    pub fn in_directory(directory: &Path) -> Self {
        Self {
            directory: directory.to_path_buf(),
        }
    }

    /// The pass kept, or none where none was ever started or what is kept is unreadable.
    pub async fn read(&self) -> Option<Started> {
        let bytes = tokio::fs::read(self.directory.join(FILE)).await.ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Keep `pass`.
    ///
    /// # Errors
    ///
    /// [`Unshared`] where it could not be written.
    pub async fn write(&self, pass: Started) -> Result<(), Unshared> {
        let bytes = serde_json::to_vec(&pass).unwrap_or_default();
        Shared::at(&self.directory)
            .write(&SharedName::new(FILE)?, bytes, KEPT)
            .await
    }
}

#[cfg(test)]
mod tests;
