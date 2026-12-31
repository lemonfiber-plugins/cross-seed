//! What this adapter says it is, and every route it answers: the contract the core asks,
//! the results cross-seed posts, and the torrent a test offers it.

use std::sync::Arc;

use axum::Router;
use lemonfiber_adapter_kit::{Kit, Readiness};
use lemonfiber_contract::adapter::{About, Release, Statement};
use lemonfiber_contract::capabilities::torrent;
use lemonfiber_contract::Spoken;

use crate::crossseed::{gate, own_file, results, CrossSeed};

/// Where cross-seed's configuration directory is, in the adapter's container, which the
/// adapter shares.
pub const ADDRESS: &str = "/cross-seed";

/// Where the rehearsal instance's configuration directory is, in the adapter's container.
pub const REHEARSAL: &str = "/rehearsal";

/// Where the data root is, in the adapter's container, mounted read-only.
pub const DATA: &str = "/data";

/// Where cross-seed answers, by its service id and the port it listens on.
pub const UPSTREAM_AT: &str = "http://cross-seed:2468";

/// Where the rehearsal instance answers, by its service id and the port it listens on.
pub const REHEARSAL_AT: &str = "http://cross-seed-rehearsal:2468";

/// Where cross-seed reaches the adapter, by its service id and the port it listens on.
pub const REACHED_AT: &str = "http://cross-seed-adapter:8080";

/// The part of `upstream.json` holding the key cross-seed answers its API to.
pub const API_KEY: &str = "api_key";

/// The part of `upstream.json` holding the token each cross-seed proves the results it
/// posts with.
pub const TOKEN: &str = "token";

/// The upstream this adapter fronts, as its project names itself.
pub const UPSTREAM: &str = "cross-seed";

include!(concat!(env!("OUT_DIR"), "/fronted.rs"));

/// The minor of `torrent.crossseed` this adapter knows every operation and field up to.
const CROSSSEED_MINOR: u32 = 1;

/// Each contract this adapter speaks, offering every operation of it.
const SPEAKS: &[Spoken] = &[torrent::crossseed::speaking(CROSSSEED_MINOR)];

/// What this adapter states of itself: what it speaks and offers, and the release it supports.
fn statement() -> Statement {
    Statement {
        speaks: SPEAKS,
        upstream: UPSTREAM,
        releases: vec![Release {
            version: RELEASE.to_owned(),
            digest: DIGEST.to_owned(),
        }],
    }
}

/// What this adapter says it is.
#[must_use]
pub fn about() -> About {
    statement().about()
}

/// The contract, served from `crossseed` under `key`, ready while cross-seed answers.
#[must_use]
pub fn kit(key: String, crossseed: Arc<CrossSeed>) -> Kit {
    let asked = Arc::clone(&crossseed);
    let ready: Readiness = Arc::new(move || {
        let asked = Arc::clone(&asked);
        Box::pin(async move { asked.answers().await })
    });
    Kit::new(key, statement())
        .ready_when(ready)
        .serving(torrent::crossseed::served(crossseed))
}

/// Every route: the contract under `key`, the results `crossseed` hears, the torrent its
/// rehearsal is offered while a test runs, and the way through to the torrent client.
pub fn router(key: String, crossseed: Arc<CrossSeed>) -> Router {
    let (heard, offered, gate) = (crossseed.results(), crossseed.offered(), crossseed.gate());
    kit(key, crossseed)
        .router()
        .merge(results::router(heard, Arc::clone(&gate)))
        .merge(own_file::router(offered))
        .merge(gate::router(gate))
}

#[cfg(test)]
mod tests;
