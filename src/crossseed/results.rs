//! What cross-seed tells the adapter about what it did with each match: one notification
//! per local item and outcome, posted to the adapter over the network the two share alone.
//!
//! cross-seed posts to each address its configuration lists, and each instance's address
//! carries the instance and the token the core writes to the adapter in its path, read
//! again for each post and compared in constant time; a post to any other path, or any
//! post while the core has written no token, is refused before its body is read. A body is
//! read only up to [`LARGEST`], one whose shape does not parse or whose parts are not
//! within [`Extra::bounded`] is refused whole, never cut short, and the outcomes
//! held are bounded at [`MOST`] per instance, the oldest let go first, so no flood of
//! posts grows what the adapter holds. They are kept in the adapter's configuration
//! directory, so a restarted adapter still holds them.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as Segments, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use lemonfiber_adapter_kit::shared::{Shared, SharedName, Unshared};
use serde::{Deserialize, Serialize};

use super::gate::Gate;

/// Where cross-seed posts its notifications, on the adapter, before the instance and the
/// token.
pub const PATH: &str = "/lemonfiber/cross-seed/results";

/// The largest notification read, in bytes.
pub const LARGEST: usize = 256 * 1024;

/// The most outcomes held for each instance.
pub const MOST: usize = 2048;

/// The most info hashes, and trackers, one notification is taken with.
pub const HASHES_MOST: usize = 64;

/// The longest name, tracker or result taken, in bytes: the longest file name Linux keeps.
pub const NAME_LONGEST: usize = 255;

/// The longest path taken, in bytes: the longest path Linux takes.
pub const PATH_LONGEST: usize = 4096;

/// The mode the outcomes are kept with: the adapter's alone.
const KEPT: u32 = 0o600;

/// The file each torrent refused as doubled is kept in, in the adapter's configuration
/// directory.
const DOUBLED: &str = "doubled.json";

/// The event a notification of results names.
const RESULTS: &str = "RESULTS";

/// Which of the two cross-seeds an outcome is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instance {
    /// The one that adds to the torrent client.
    Live,
    /// The rehearsal beside it, which adds nothing.
    Rehearsal,
}

impl Instance {
    /// The instance's segment in the path it posts to.
    #[must_use]
    pub fn segment(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Rehearsal => "rehearsal",
        }
    }

    /// The instance a path segment names.
    #[must_use]
    pub fn named(segment: &str) -> Option<Self> {
        [Self::Live, Self::Rehearsal]
            .into_iter()
            .find(|instance| instance.segment() == segment)
    }

    /// The file its outcomes are kept in, in the adapter's configuration directory.
    fn file(self) -> String {
        format!("results-{}.json", self.segment())
    }
}

/// What cross-seed did with one match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// The match's info hash.
    pub info_hash: String,
    /// The tracker it is on.
    pub tracker: String,
    /// The match's name, which its link is named after.
    pub name: String,
    /// What cross-seed did: `INJECTED`, `SAVED` or `FAILURE`.
    pub result: String,
    /// The local item's path, where cross-seed read it from the disk.
    pub path: Option<String>,
}

#[derive(Deserialize)]
struct Posted {
    extra: Extra,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extra {
    event: String,
    name: String,
    info_hashes: Vec<String>,
    trackers: Vec<String>,
    result: String,
    searchee: Searchee,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Searchee {
    info_hash: Option<String>,
    path: Option<String>,
}

impl Extra {
    /// Whether every part is within what is taken: at most [`HASHES_MOST`] info hashes and
    /// trackers, each info hash one of a v1 or v2 torrent, and no name, tracker, result or
    /// path longer than [`NAME_LONGEST`] or [`PATH_LONGEST`].
    fn bounded(&self) -> bool {
        let named = |text: &String| text.len() <= NAME_LONGEST;
        self.info_hashes.len() <= HASHES_MOST
            && self.trackers.len() <= HASHES_MOST
            && self.info_hashes.iter().all(|hash| info_hash(hash))
            && self.searchee.info_hash.as_deref().is_none_or(info_hash)
            && named(&self.name)
            && named(&self.result)
            && self.trackers.iter().all(named)
            && self
                .searchee
                .path
                .as_ref()
                .is_none_or(|path| path.len() <= PATH_LONGEST)
    }
}

/// Whether `text` is a torrent's info hash: 40 hexadecimal digits for v1, 64 for v2.
fn info_hash(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The outcomes cross-seed has posted, for each instance.
pub struct Results {
    directory: PathBuf,
    live: Mutex<VecDeque<Outcome>>,
    rehearsal: Mutex<VecDeque<Outcome>>,
    doubled: Mutex<VecDeque<String>>,
}

impl Results {
    /// The outcomes kept in `directory`, each post to be proved with the token the core
    /// last wrote there.
    #[must_use]
    pub fn kept_in(directory: &Path) -> Self {
        let read = |instance: Instance| {
            std::fs::read(directory.join(instance.file()))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<VecDeque<Outcome>>(&bytes).ok())
                .unwrap_or_default()
        };
        Self {
            directory: directory.to_path_buf(),
            live: Mutex::new(read(Instance::Live)),
            rehearsal: Mutex::new(read(Instance::Rehearsal)),
            doubled: Mutex::new(
                std::fs::read(directory.join(DOUBLED))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or_default(),
            ),
        }
    }

    /// Whether the torrent `info_hash` was last refused as its data seeds on its tracker
    /// already.
    #[must_use]
    pub fn is_doubled(&self, info_hash: &str) -> bool {
        let held = self.doubled.lock().unwrap_or_else(PoisonError::into_inner);
        held.iter().any(|one| one.eq_ignore_ascii_case(info_hash))
    }

    /// Forget each torrent refused as its data seeds already: another client is handed, which
    /// said nothing of any.
    pub async fn none_doubled(&self) {
        let held = {
            let mut held = self.doubled.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *held)
        };
        if !held.is_empty() {
            let _ = self.written(DOUBLED, b"[]".to_vec()).await;
        }
    }

    /// Note whether the torrent `info_hash` was refused as its data seeds on its tracker
    /// already, kept where that is news and it can be.
    pub async fn doubled(&self, info_hash: &str, refused: bool) {
        if self.is_doubled(info_hash) == refused {
            return;
        }
        let kept = {
            let mut held = self.doubled.lock().unwrap_or_else(PoisonError::into_inner);
            held.retain(|one| !one.eq_ignore_ascii_case(info_hash));
            if refused {
                held.push_back(info_hash.to_owned());
            }
            let over = held.len().saturating_sub(MOST);
            held.drain(..over);
            serde_json::to_vec(&*held).unwrap_or_default()
        };
        let _ = self.written(DOUBLED, kept).await;
    }

    /// The outcomes held for `instance`.
    fn held(&self, instance: Instance) -> &Mutex<VecDeque<Outcome>> {
        match instance {
            Instance::Live => &self.live,
            Instance::Rehearsal => &self.rehearsal,
        }
    }

    /// The latest outcome `instance` posted for the match `info_hash`.
    #[must_use]
    pub fn of(&self, instance: Instance, info_hash: &str) -> Option<Outcome> {
        self.held(instance)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .rev()
            .find(|outcome| outcome.info_hash.eq_ignore_ascii_case(info_hash))
            .cloned()
    }

    /// Take one notification's body from `instance`: what cross-seed is answered where it
    /// is refused or holds nothing to keep, or what `instance` then holds, to keep.
    fn heard(&self, instance: Instance, body: &[u8]) -> Result<Vec<u8>, StatusCode> {
        let Ok(posted) = serde_json::from_slice::<Posted>(body) else {
            return Err(StatusCode::BAD_REQUEST);
        };
        let extra = posted.extra;
        if extra.event != RESULTS {
            return Err(StatusCode::NO_CONTENT);
        }
        if !extra.bounded() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let mut held = self
            .held(instance)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (info_hash, tracker) in extra.info_hashes.into_iter().zip(extra.trackers) {
            held.retain(|outcome| !outcome.info_hash.eq_ignore_ascii_case(&info_hash));
            held.push_back(Outcome {
                info_hash,
                tracker,
                name: extra.name.clone(),
                result: extra.result.clone(),
                path: extra.searchee.path.clone(),
            });
            while held.len() > MOST {
                held.pop_front();
            }
        }
        serde_json::to_vec(&*held).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// Keep what `instance` holds, `kept`, owner-only in the adapter's configuration
    /// directory.
    async fn keep(&self, instance: Instance, kept: Vec<u8>) -> Result<(), Unshared> {
        self.written(&instance.file(), kept).await
    }

    /// Write `kept` to `file` in the adapter's configuration directory, owner-only.
    async fn written(&self, file: &str, kept: Vec<u8>) -> Result<(), Unshared> {
        Shared::at(&self.directory)
            .write(&SharedName::new(file)?, kept, KEPT)
            .await
    }

    /// The token each post is proved with, as the core last wrote it, or none where it
    /// wrote none.
    fn token(&self) -> Option<String> {
        lemonfiber_adapter_kit::upstream_in(&self.directory)
            .ok()
            .and_then(|parts| parts.get(crate::adapter::TOKEN).cloned())
            .filter(|token| !token.is_empty())
    }

    /// The path an instance posts to, under the adapter's address, or none where the core
    /// wrote no token.
    #[must_use]
    pub fn path_for(&self, instance: Instance) -> Option<String> {
        self.token()
            .map(|token| format!("{PATH}/{}/{token}", instance.segment()))
    }
}

/// The route cross-seed posts its notifications to, what `gate` refused let go of after each.
pub fn router(results: Arc<Results>, gate: Arc<Gate>) -> Router {
    Router::new()
        .route(&format!("{PATH}/{{instance}}/{{token}}"), post(posted))
        .layer(DefaultBodyLimit::max(LARGEST))
        .with_state((results, gate))
}

/// One notification posted.
async fn posted(
    State((results, gate)): State<(Arc<Results>, Arc<Gate>)>,
    Segments((instance, token)): Segments<(String, String)>,
    body: Bytes,
) -> StatusCode {
    if !results
        .token()
        .is_some_and(|mine| lemonfiber_adapter_kit::same_secret(&mine, &token))
    {
        return StatusCode::UNAUTHORIZED;
    }
    let Some(instance) = Instance::named(&instance) else {
        return StatusCode::NOT_FOUND;
    };
    match results.heard(instance, &body) {
        Ok(kept) => match results.keep(instance, kept).await {
            Ok(()) => {
                gate.let_go().await;
                StatusCode::NO_CONTENT
            }
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
        },
        Err(answered) => answered,
    }
}

#[cfg(test)]
mod tests;
