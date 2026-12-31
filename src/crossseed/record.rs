//! The record cross-seed keeps, `cross-seed.db` in its configuration directory, read and
//! never written.
//!
//! cross-seed keeps it in write-ahead log mode. It is opened read-only through a
//! `mode=ro` URI, which reads what cross-seed has committed to the write-ahead log as well
//! as the database, takes no write lock and holds a read snapshot only while one query
//! runs. `immutable` is never set: it skips the log, and so misses what cross-seed has
//! not yet written back to the database. A cross-seed that stopped cleanly removes its log, and a read-only
//! opening then fails, so the record is read only while cross-seed runs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension as _};

use super::torrent::{host, File};

/// The file the record is, in cross-seed's configuration directory.
pub const FILE: &str = "cross-seed.db";

/// How long a query waits for cross-seed to finish writing back its log.
const BUSY: Duration = Duration::from_secs(2);

/// The most decisions read at once.
pub const MOST: u32 = 5000;

/// The decisions cross-seed records for a torrent of an item's data: one the client does not
/// hold, and one it does.
const SAME_DATA: [&str; 5] = [
    "MATCH",
    "MATCH_SIZE_ONLY",
    "MATCH_PARTIAL",
    "SAME_INFO_HASH",
    "INFO_HASH_ALREADY_EXISTS",
];

/// One indexer cross-seed asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexer {
    /// Its name, or its address where cross-seed has not read one.
    pub name: String,
    /// Its Torznab address.
    pub url: String,
    /// The key it is asked with.
    pub key: String,
    /// What went wrong the last time it was asked, or none where nothing did.
    pub status: Option<String>,
}

/// One decision cross-seed recorded for a candidate on an indexer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    /// The local item, as cross-seed names it.
    pub item: String,
    /// The candidate's download link, which names the tracker's host.
    pub guid: String,
    /// The candidate's info hash, where cross-seed read one.
    pub info_hash: Option<String>,
    /// The decision, in cross-seed's words.
    pub decision: String,
}

/// One torrent of the client's cross-seed read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// The torrent's name.
    pub name: String,
    /// Where the client saves it.
    pub save_path: String,
    /// Each file within it.
    pub files: Vec<File>,
}

/// Why the record could not be read.
#[derive(Debug)]
pub enum Unread {
    /// It could not be opened read-only: cross-seed is not running, or has never run.
    Closed,
    /// A query failed.
    Failed(rusqlite::Error),
}

impl From<rusqlite::Error> for Unread {
    fn from(why: rusqlite::Error) -> Self {
        Self::Failed(why)
    }
}

/// The record in one configuration directory.
#[derive(Debug, Clone)]
pub struct Record {
    path: PathBuf,
}

impl Record {
    /// The record in the configuration directory at `directory`.
    #[must_use]
    pub fn in_directory(directory: &Path) -> Self {
        Self {
            path: directory.join(FILE),
        }
    }

    /// The record opened read-only.
    fn opened(&self) -> Result<Connection, Unread> {
        let uri = format!("file:{}?mode=ro", self.path.display());
        let connection = Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| Unread::Closed)?;
        connection.busy_timeout(BUSY)?;
        connection
            .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
            .map_err(|_| Unread::Closed)?;
        Ok(connection)
    }

    /// When the job `name` last ran, in milliseconds, or none where it never has.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn last_run(&self, name: &str) -> Result<Option<i64>, Unread> {
        Ok(self
            .opened()?
            .query_row(
                "SELECT last_run FROM job_log WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Each indexer cross-seed asks now.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn indexers(&self) -> Result<Vec<Indexer>, Unread> {
        let connection = self.opened()?;
        let mut asked = connection.prepare(
            "SELECT coalesce(name, url), url, coalesce(apikey, ''), status FROM indexer \
             WHERE active ORDER BY id",
        )?;
        let indexers = asked
            .query_map([], |row| {
                Ok(Indexer {
                    name: row.get(0)?,
                    url: row.get(1)?,
                    key: row.get(2)?,
                    status: row.get(3)?,
                })
            })
            .and_then(Iterator::collect::<Result<Vec<Indexer>, _>>)?;
        for one in &indexers {
            lemonfiber_adapter_kit::presented(&one.key);
        }
        Ok(indexers)
    }

    /// Each decision cross-seed recorded at or after `since`, in milliseconds, at most
    /// [`MOST`], the latest first.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn decided_since(&self, since: i64) -> Result<Vec<Decided>, Unread> {
        let connection = self.opened()?;
        let mut asked = connection.prepare(
            "SELECT searchee.name, decision.guid, decision.info_hash, decision.decision \
             FROM decision JOIN searchee ON searchee.id = decision.searchee_id \
             WHERE decision.last_seen >= ?1 ORDER BY decision.last_seen DESC, decision.id DESC \
             LIMIT ?2",
        )?;
        let decided = asked
            .query_map(rusqlite::params![since, MOST], |row| {
                Ok(Decided {
                    item: row.get(0)?,
                    guid: row.get(1)?,
                    info_hash: row.get(2)?,
                    decision: row.get(3)?,
                })
            })
            .and_then(Iterator::collect)?;
        Ok(decided)
    }

    /// The download link of the latest torrent an indexer answered, at or after `since` in
    /// milliseconds, that holds the data of the client's torrent `info_hash`, itself or
    /// another; none where none did.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn answered(&self, info_hash: &str, since: i64) -> Result<Option<String>, Unread> {
        let connection = self.opened()?;
        let mut asked = connection.prepare(
            "SELECT decision.guid, decision.decision FROM decision \
             JOIN searchee ON searchee.id = decision.searchee_id \
             JOIN client_searchee ON client_searchee.title = searchee.name \
             WHERE client_searchee.info_hash = ?1 AND decision.last_seen >= ?2 \
             ORDER BY decision.last_seen DESC, decision.id DESC",
        )?;
        let decided: Vec<(String, String)> = asked
            .query_map(rusqlite::params![info_hash, since], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .and_then(Iterator::collect)?;
        Ok(decided
            .into_iter()
            .find(|(_, decision)| SAME_DATA.contains(&decision.as_str()))
            .map(|(guid, _)| guid))
    }

    /// `hosts`, with every host an indexer that has one of them has answered a torrent of.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn hosts_beside(&self, hosts: &BTreeSet<String>) -> Result<BTreeSet<String>, Unread> {
        let connection = self.opened()?;
        let mut asked =
            connection.prepare("SELECT trackers FROM indexer WHERE trackers IS NOT NULL")?;
        let listed: Vec<String> = asked
            .query_map([], |row| row.get(0))
            .and_then(Iterator::collect)?;
        let mut beside = hosts.clone();
        for one in listed {
            let named: Vec<String> = serde_json::from_str(&one).unwrap_or_default();
            let named: BTreeSet<String> = named.iter().filter_map(|at| host(at)).collect();
            if !named.is_disjoint(hosts) {
                beside.extend(named);
            }
        }
        Ok(beside)
    }

    /// Whether an indexer was searched, at or after `since` in milliseconds, for the
    /// client's torrent `info_hash`.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn searched(&self, info_hash: &str, since: i64) -> Result<bool, Unread> {
        Ok(self.opened()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM timestamp \
             JOIN searchee ON searchee.id = timestamp.searchee_id \
             JOIN client_searchee ON client_searchee.title = searchee.name \
             WHERE client_searchee.info_hash = ?1 AND timestamp.last_searched >= ?2)",
            rusqlite::params![info_hash, since],
            |row| row.get(0),
        )?)
    }

    /// The torrent of the client's named `name`, or none where cross-seed read none.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn held(&self, name: &str) -> Result<Option<Held>, Unread> {
        let found: Option<(String, String, String)> = self
            .opened()?
            .query_row(
                "SELECT name, save_path, files FROM client_searchee WHERE name = ?1 LIMIT 1",
                [name],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        Ok(found.map(|(name, save_path, files)| Held {
            name,
            save_path,
            files: listed(&files),
        }))
    }

    /// Each directory the client saves a torrent into that cross-seed read.
    ///
    /// # Errors
    ///
    /// [`Unread`] where the record could not be read.
    pub fn save_paths(&self) -> Result<Vec<String>, Unread> {
        let connection = self.opened()?;
        let mut asked = connection
            .prepare("SELECT DISTINCT save_path FROM client_searchee ORDER BY save_path")?;
        let paths = asked
            .query_map([], |row| row.get(0))
            .and_then(Iterator::collect)?;
        Ok(paths)
    }
}

/// Each file in the files cross-seed records of a client's torrent, a JSON list of objects
/// each naming its `path` and `length`; none where it holds none it can read.
fn listed(files: &str) -> Vec<File> {
    serde_json::from_str(files).unwrap_or_default()
}

#[cfg(test)]
mod tests;
