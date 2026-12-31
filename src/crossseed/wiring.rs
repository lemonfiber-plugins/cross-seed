//! What lemonfiber hands cross-seed, the torrent client and the indexers, and how each
//! instance is told it: a file beside its configuration, which its configuration reads
//! last, so what is handed holds over what the operator set by hand.
//!
//! What was last handed is kept owner-only in the adapter's configuration directory, so
//! handing the client keeps the indexers handed before and the other way round, and each
//! instance's file is written from it whole. cross-seed reads its configuration only when
//! it starts, so a file written anew is in force once it restarts. cross-seed adds its
//! matches to the client and links each into the link directory; its rehearsal reaches the
//! client read-only and saves what it matches instead, linking nothing.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use lemonfiber_adapter_kit::shared::{Shared, SharedName, Unshared};
use lemonfiber_ports::service::{Credential, CrossSeedClient, TorznabFeed};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::results::Instance;
use super::LINK_DIRECTORY;

/// The file each instance reads what is handed from, beside its configuration.
pub const FILE: &str = "lemonfiber.json";

/// The file each instance leaves the digest of what it read from [`FILE`] in as it starts.
pub const READ: &str = "lemonfiber.read";

/// The file what was last handed is kept in, in the adapter's configuration directory.
const GIVEN: &str = "given.json";

/// The mode both are written with: their owner's alone.
pub const KEPT: u32 = 0o600;

/// The protocol of qBittorrent, as it is handed and as cross-seed names it.
pub const QBITTORRENT: &str = "qbittorrent";

/// The protocol of Transmission, as it is handed and as cross-seed names it.
pub const TRANSMISSION: &str = "transmission";

/// Where Transmission answers its RPC.
pub const TRANSMISSION_RPC: &str = "/transmission/rpc";

/// What the instance that adds does with a match, once it has a client to add to.
const INJECT: &str = "inject";

/// What the rehearsal does with every match, and what both do before a client is handed.
const SAVE: &str = "save";

/// How both match: a match of the item's data, or of every file but a few small ones the
/// torrent adds, which cross-seed calls partial.
const MATCH_MODE: &str = "partial";

/// How both link a match: as a hardlink, which cross-seed never forms across two
/// filesystems and never falls back from to a copy.
const LINK_TYPE: &str = "hardlink";

/// The most a match may still download before it is resumed: nothing, so one short of a
/// piece stays paused.
const RESUMED_SHORT_BY: u64 = 0;

/// How both match and link, whatever the operator set by hand: every piece checked before
/// a match seeds, and an item of any kind searched, not videos alone.
fn matching() -> Map<String, Value> {
    [
        ("matchMode", json!(MATCH_MODE)),
        ("linkType", json!(LINK_TYPE)),
        ("skipRecheck", json!(false)),
        ("autoResumeMaxDownload", json!(RESUMED_SHORT_BY)),
        ("includeNonVideos", json!(true)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// What was last handed: the torrent client and the indexers, each none until it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Given {
    /// The torrent client.
    pub client: Option<CrossSeedClient>,
    /// Each indexer's feed.
    pub indexers: Option<Vec<TorznabFeed>>,
}

impl Given {
    /// Keep the client's password and each indexer's key out of every refusal of the operation
    /// under way.
    fn presented(&self) {
        let password = self.client.iter().map(|client| match &client.credential {
            Credential::UserPass { password, .. } => password.as_str(),
            _ => "",
        });
        let keys = self
            .indexers
            .iter()
            .flatten()
            .map(|feed| feed.api_key.as_str());
        password
            .chain(keys)
            .for_each(lemonfiber_adapter_kit::presented);
    }
}

/// What was last handed, kept in the adapter's configuration directory.
pub struct Wiring {
    directory: PathBuf,
}

impl Wiring {
    /// What is kept in `directory`.
    #[must_use]
    pub fn in_directory(directory: &Path) -> Self {
        Self {
            directory: directory.to_path_buf(),
        }
    }

    /// What was last handed, or nothing where nothing was or what is kept is unreadable.
    pub async fn given(&self) -> Given {
        let Ok(bytes) = tokio::fs::read(self.directory.join(GIVEN)).await else {
            return Given::default();
        };
        let given: Given = serde_json::from_slice(&bytes).unwrap_or_default();
        given.presented();
        given
    }

    /// Keep `given`.
    ///
    /// # Errors
    ///
    /// [`Unshared`] where it could not be written.
    pub async fn keep(&self, given: &Given) -> Result<(), Unshared> {
        let bytes = serde_json::to_vec(given).unwrap_or_default();
        Shared::at(&self.directory)
            .write(&SharedName::new(GIVEN)?, bytes, KEPT)
            .await
    }
}

/// Whether the instance whose configuration is in `directory` runs with `text`, by the digest
/// it left of what it read as it started. One that left none is taken to.
pub async fn runs_with(directory: &Path, text: &[u8]) -> bool {
    tokio::fs::read_to_string(directory.join(READ))
        .await
        .map_or(true, |left| left.trim() == digest(text))
}

/// The SHA-256 of `text`, in hex.
#[must_use]
pub fn digest(text: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, text)
        .as_ref()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Where `feed` is asked, as cross-seed keeps it: its address without a query.
#[must_use]
pub fn feed_at(feed: &TorznabFeed) -> Option<String> {
    Url::parse(&feed.url)
        .ok()
        .map(|url| format!("{}{}", url.origin().ascii_serialization(), url.path()))
}

/// The address `client` is reached at, with its username and password, or why it cannot
/// be: cross-seed adds to qBittorrent and Transmission, each with a username and password.
///
/// # Errors
///
/// Why `client` is none cross-seed can add to.
pub fn client_url(client: &CrossSeedClient) -> Result<Url, &'static str> {
    let path = match client.protocol.0.as_str() {
        QBITTORRENT => "",
        TRANSMISSION => TRANSMISSION_RPC,
        _ => return Err("it adds to qBittorrent or Transmission alone"),
    };
    let Credential::UserPass { username, password } = &client.credential else {
        return Err("it signs in to the torrent client with a username and password");
    };
    Url::parse(&format!("http://{}:{}{path}", client.host, client.port))
        .ok()
        .and_then(|mut url| {
            url.set_username(username).ok()?;
            url.set_password(Some(password)).ok()?;
            Some(url)
        })
        .ok_or("where the torrent client is reached is not an address")
}

/// The torrent client as `instance` lists it: its protocol, `readonly:` where it is only read,
/// and the way through the adapter to it, with the `secret` made for that instance.
fn client_entry(
    client: &CrossSeedClient,
    instance: Instance,
    secret: &str,
) -> Result<String, &'static str> {
    client_url(client)?;
    let only = match instance {
        Instance::Live => "",
        Instance::Rehearsal => "readonly:",
    };
    let protocol = &client.protocol.0;
    let at = super::gate::reached_at(protocol, instance, secret);
    Ok(format!("{protocol}:{only}{at}"))
}

/// The feed as cross-seed lists it: its address with its key.
fn feed_entry(feed: &TorznabFeed) -> Result<String, &'static str> {
    Url::parse_with_params(&feed.url, [("apikey", feed.api_key.as_str())])
        .map(String::from)
        .map_err(|_| "where an indexer's feed is reached is not an address")
}

/// The file `instance` reads what is handed from, with `given`, reaching the torrent client
/// with `secret` and posting its results to `webhook` where there is one.
///
/// # Errors
///
/// Why what is given cannot be told cross-seed.
pub fn rendered(
    given: &Given,
    instance: Instance,
    secret: &str,
    webhook: Option<&str>,
) -> Result<Vec<u8>, &'static str> {
    let mut told = matching();
    if let Some(client) = &given.client {
        let adds = instance == Instance::Live;
        told.insert(
            "torrentClients".to_owned(),
            json!([client_entry(client, instance, secret)?]),
        );
        told.insert("useClientTorrents".to_owned(), json!(true));
        told.insert("dataDirs".to_owned(), json!([]));
        let links: &[&str] = if adds { &[LINK_DIRECTORY] } else { &[] };
        told.insert("linkDirs".to_owned(), json!(links));
        told.insert("action".to_owned(), json!(if adds { INJECT } else { SAVE }));
    }
    if let Some(indexers) = &given.indexers {
        let feeds = indexers
            .iter()
            .map(feed_entry)
            .collect::<Result<Vec<_>, _>>()?;
        told.insert("torznab".to_owned(), json!(feeds));
    }
    if let Some(webhook) = webhook {
        told.insert("notificationWebhookUrls".to_owned(), json!([webhook]));
    }
    let mut text = serde_json::to_vec_pretty(&Value::Object(told)).unwrap_or_default();
    text.push(b'\n');
    Ok(text)
}

#[cfg(test)]
mod tests;
