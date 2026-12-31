//! The secret made for each cross-seed, kept in the adapter's configuration directory.

use std::path::Path;

use lemonfiber_adapter_kit::shared::{Shared, SharedName, Unshared};
use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::crossseed::results::Instance;
use crate::crossseed::torrent::hexed;
use crate::crossseed::wiring::KEPT;

/// The file they are kept in.
const FILE: &str = "client-secrets.json";

/// How many random bytes each is made of.
const LENGTH: usize = 32;

/// The secret of each.
#[derive(Serialize, Deserialize)]
struct Secrets {
    live: String,
    rehearsal: String,
}

/// Those kept in `configuration`, where they are.
fn kept(configuration: &Path) -> Option<Secrets> {
    serde_json::from_slice(&std::fs::read(configuration.join(FILE)).ok()?).ok()
}

/// The secret made for `instance`, where one was.
#[must_use]
pub fn of(configuration: &Path, instance: Instance) -> Option<String> {
    kept(configuration).map(|secrets| match instance {
        Instance::Live => secrets.live,
        Instance::Rehearsal => secrets.rehearsal,
    })
}

/// Make one for each and keep them in `configuration`, where none is kept.
///
/// # Errors
///
/// [`Unshared`] where they could not be written.
pub async fn made(configuration: &Path) -> Result<(), Unshared> {
    if kept(configuration).is_some() {
        return Ok(());
    }
    let secret = || {
        let mut bytes = [0; LENGTH];
        SystemRandom::new()
            .fill(&mut bytes)
            .map(|()| hexed(&bytes))
            .unwrap_or_default()
    };
    let secrets = Secrets {
        live: secret(),
        rehearsal: secret(),
    };
    let bytes = serde_json::to_vec(&secrets).unwrap_or_default();
    Shared::at(configuration)
        .write(&SharedName::new(FILE)?, bytes, KEPT)
        .await
}
