//! Testing cross-seed with a file of lemonfiber's own, where the torrent client holds nothing.
//!
//! Two torrents of the file are made, of the same data and with different info hashes, each
//! private and naming no tracker. The first is added to the client; the second is offered to
//! the rehearsal instance alone, which answers from what the client holds whether it matches,
//! searches no indexer for it and adds it nowhere. The first is then taken out of the client
//! again. The test runs to its end once begun, whether or not the core still waits for it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as Held, PoisonError};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use lemonfiber_ports::http::{Http, Method, Request};
use lemonfiber_ports::service::{
    CrossSeedClient, CrossSeedFileTested, TestFileMatch, CROSS_SEED_TEST_FILE,
};
use tokio::sync::Mutex;

use super::client::signing::SigningIn;
use super::client::TorrentClient;
use super::torrent;

/// Where the rehearsal instance fetches the second torrent, on the adapter, while a test runs.
pub const OFFERED: &str = "/lemonfiber/cross-seed/test.torrent";

/// The largest file tested with, in bytes: one piece.
pub const LARGEST: usize = torrent::PIECE;

/// What sets the torrent the client holds apart from the one offered.
const HOLDING: &str = "lemonfiber-held";

/// What sets the torrent offered apart from the one the client holds.
const OFFERING: &str = "lemonfiber-offered";

/// The tracker the second torrent is offered as being on.
const TRACKER: &str = "lemonfiber";

/// How long the client is given to hold every piece of the first torrent.
pub const COMPLETE_WITHIN: Duration = Duration::from_secs(30);

/// How often it is looked at until then.
pub const LOOK_EVERY: Duration = Duration::from_millis(500);

/// The status cross-seed answers a torrent it matched with.
const MATCHED: u16 = 200;

/// The status it answers one it matched nothing with.
const UNMATCHED: u16 = 204;

/// The second torrent while a test offers it, one test at a time.
#[derive(Default)]
pub struct Offered {
    metainfo: Held<Option<Vec<u8>>>,
    turn: Mutex<()>,
}

impl Offered {
    /// Offer `metainfo`, or nothing.
    fn offer(&self, metainfo: Option<Vec<u8>>) {
        *self.metainfo.lock().unwrap_or_else(PoisonError::into_inner) = metainfo;
    }

    /// What is offered now.
    fn now(&self) -> Option<Vec<u8>> {
        self.metainfo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The route the second torrent is fetched at: nothing there while no test runs.
pub fn router(offered: Arc<Offered>) -> Router {
    Router::new()
        .route(OFFERED, get(fetched))
        .with_state(offered)
}

async fn fetched(State(offered): State<Arc<Offered>>) -> Result<Vec<u8>, StatusCode> {
    offered.now().ok_or(StatusCode::NOT_FOUND)
}

/// The rehearsal instance, as a test asks it.
pub struct Rehearsal {
    /// Where it answers.
    pub at: String,
    /// The directory it saves what it matches in, in the adapter's container.
    pub output: PathBuf,
    /// The headers it takes its key in.
    pub headers: Vec<(String, String)>,
}

/// One test with a file.
pub struct Testing {
    /// What the rehearsal is asked over.
    pub http: Arc<dyn Http>,
    /// What the torrent client is asked over.
    pub clients: Arc<SigningIn>,
    /// The torrent client.
    pub client: CrossSeedClient,
    /// The rehearsal instance.
    pub rehearsal: Rehearsal,
    /// Where the second torrent is offered.
    pub offered: Arc<Offered>,
    /// What the file holds.
    pub contents: Vec<u8>,
    /// The directory it is in, as the torrent client sees it.
    pub directory: String,
}

impl Testing {
    /// Run the test, taking out again whatever it put in.
    pub async fn run(self) -> CrossSeedFileTested {
        let _turn = self.offered.turn.lock().await;
        let (holding, held) = torrent::made(CROSS_SEED_TEST_FILE, &self.contents, HOLDING);
        let (offering, offered) = torrent::made(CROSS_SEED_TEST_FILE, &self.contents, OFFERING);
        let mut client = match self.clients.signed_in(&self.client).await {
            Ok(client) => client,
            Err(why) => return unmatched(&why, None),
        };
        if let Err(why) = client.remove(&held).await {
            return unmatched(&why, None);
        }
        let came_to = self.matched(&mut client, (&holding, &held), offering).await;
        self.offered.offer(None);
        let left = (!gone(&mut client, &held).await).then(|| CROSS_SEED_TEST_FILE.to_owned());
        unsaved(&self.rehearsal.output, &offered).await;
        match came_to {
            Ok(()) => CrossSeedFileTested {
                matched: TestFileMatch::Matched,
                left,
            },
            Err(why) => unmatched(&why, left),
        }
    }

    /// Whether the rehearsal matches `offering` once the client holds `holding`, or why not.
    async fn matched(
        &self,
        client: &mut TorrentClient,
        (holding, held): (&[u8], &str),
        offering: Vec<u8>,
    ) -> Result<(), String> {
        client.add(holding, &self.directory).await?;
        complete(client, held).await?;
        self.offered.offer(Some(offering));
        let link = format!("{}{OFFERED}", crate::adapter::REACHED_AT);
        let body = serde_json::json!({
            "name": CROSS_SEED_TEST_FILE,
            "guid": link,
            "link": link,
            "tracker": TRACKER,
        });
        let answer = self
            .http
            .send(&Request {
                method: Method::Post,
                url: format!("{}/api/announce", self.rehearsal.at),
                headers: self.rehearsal.headers.clone(),
                body: Some(body.to_string()),
                pinned: None,
                deadline: None,
            })
            .await
            .map_err(|_| "cross-seed's rehearsal did not answer".to_owned())?;
        match answer.status {
            MATCHED => Ok(()),
            UNMATCHED => Err("cross-seed did not match it with what the client holds".to_owned()),
            status => Err(format!("cross-seed's rehearsal answered {status}")),
        }
    }
}

/// A test that matched nothing, and why, `left` still in the client.
pub(super) fn unmatched(why: &str, left: Option<String>) -> CrossSeedFileTested {
    CrossSeedFileTested {
        matched: TestFileMatch::Unmatched {
            why: why.to_owned(),
        },
        left,
    }
}

/// Wait until `client` holds every piece of the torrent `info_hash` names.
async fn complete(client: &mut TorrentClient, info_hash: &str) -> Result<(), String> {
    let mut left = COMPLETE_WITHIN;
    loop {
        let held = client.held().await?;
        if held
            .iter()
            .any(|one| one.info_hash.eq_ignore_ascii_case(info_hash) && one.complete)
        {
            return Ok(());
        }
        if left.is_zero() {
            return Err(format!(
                "the torrent client did not hold it whole within {} seconds",
                COMPLETE_WITHIN.as_secs()
            ));
        }
        tokio::time::sleep(LOOK_EVERY).await;
        left = left.saturating_sub(LOOK_EVERY);
    }
}

/// Whether the torrent `info_hash` names is out of `client`, taken out where it was in.
async fn gone(client: &mut TorrentClient, info_hash: &str) -> bool {
    let mut left = COMPLETE_WITHIN;
    while !left.is_zero() {
        let removed = client.remove(info_hash).await;
        let held = client.held().await;
        if removed.is_ok()
            && held.is_ok_and(|held| {
                !held
                    .iter()
                    .any(|one| one.info_hash.eq_ignore_ascii_case(info_hash))
            })
        {
            return true;
        }
        tokio::time::sleep(LOOK_EVERY).await;
        left = left.saturating_sub(LOOK_EVERY);
    }
    false
}

/// Remove from `output` each torrent the rehearsal saved under `info_hash`.
async fn unsaved(output: &Path, info_hash: &str) {
    let Ok(mut saved) = tokio::fs::read_dir(output).await else {
        return;
    };
    while let Ok(Some(one)) = saved.next_entry().await {
        if one.file_name().to_string_lossy().contains(info_hash) {
            let _ = tokio::fs::remove_file(one.path()).await;
        }
    }
}

#[cfg(test)]
mod tests;
