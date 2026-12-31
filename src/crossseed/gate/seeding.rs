//! What the torrent client seeds, by tracker and by the size of each file, as far as telling a
//! doubled torrent asks for it: what it holds is read again after a moment, and the files of a
//! torrent, which never change, once.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use crate::crossseed::client::TorrentClient;
use crate::crossseed::torrent::Described;

/// How long what the client holds is gone by before it is read again. What is added here in the
/// meantime is counted at once.
const FRESH: Duration = Duration::from_secs(10);

/// How much of a torrent's data has to be another's for it to be the same data, in hundredths:
/// what is left are the small files one uploader adds and another does not.
pub const SAME: u64 = 95;

/// One torrent the client holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seeding {
    /// Its info hash.
    pub info_hash: String,
    /// Its size in bytes.
    pub size: u64,
    /// Whether it counts as seeding: it is whole, or cross-seed added it on files that are.
    pub seeds: bool,
    /// The host of each tracker it names, where the client lists them.
    pub hosts: Option<BTreeSet<String>>,
}

/// What the client seeds, as last read.
#[derive(Default)]
pub struct Seeds {
    read: Option<Instant>,
    held: Vec<Seeding>,
    files: BTreeMap<String, Vec<u64>>,
}

impl Seeds {
    /// Whether `client` seeds the data of `torrent` on one of `hosts` already, itself aside.
    ///
    /// # Errors
    ///
    /// Why the client did not say.
    pub async fn hold(
        &mut self,
        client: &mut TorrentClient,
        torrent: &Described,
        hosts: &BTreeSet<String>,
    ) -> Result<bool, String> {
        if self.read.is_none_or(|at| at.elapsed() > FRESH) {
            self.held = client.seeding().await?;
            self.read = Some(Instant::now());
            let held: BTreeSet<&String> = self.held.iter().map(|one| &one.info_hash).collect();
            self.files.retain(|info_hash, _| held.contains(info_hash));
        }
        let sizes: Vec<u64> = torrent.files.iter().map(|file| file.length).collect();
        let whole: u64 = sizes.iter().sum();
        for one in &mut self.held {
            let itself = one.info_hash.eq_ignore_ascii_case(&torrent.info_hash);
            if itself || !one.seeds || one.size < needed(whole) {
                continue;
            }
            if one.hosts.as_ref().is_some_and(|on| on.is_disjoint(hosts)) {
                continue;
            }
            if !self.files.contains_key(&one.info_hash) {
                let read = client.sizes(&one.info_hash).await?;
                self.files.insert(one.info_hash.clone(), read);
            }
            let held = self.files.get(&one.info_hash).cloned().unwrap_or_default();
            if shared(sizes.clone(), held) < needed(whole) {
                continue;
            }
            if one.hosts.is_none() {
                one.hosts = Some(client.trackers(&one.info_hash).await?);
            }
            if !one.hosts.iter().all(|on| on.is_disjoint(hosts)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Count `torrent`, which the client just took, as seeding.
    pub fn took(&mut self, torrent: Described) {
        let sizes: Vec<u64> = torrent.files.iter().map(|file| file.length).collect();
        self.held.push(Seeding {
            info_hash: torrent.info_hash.clone(),
            size: sizes.iter().sum(),
            seeds: true,
            hosts: Some(torrent.hosts),
        });
        self.files.insert(torrent.info_hash, sizes);
    }
}

/// How many bytes of `whole` have to be another's for it to be the same data.
fn needed(whole: u64) -> u64 {
    whole.saturating_mul(SAME).div_ceil(100).max(1)
}

/// How many bytes of the files of `sizes` have a file of the same size among those of `held`,
/// each of which stands for one.
fn shared(mut sizes: Vec<u64>, mut held: Vec<u64>) -> u64 {
    sizes.sort_unstable();
    held.sort_unstable();
    let mut held = held.into_iter().peekable();
    let mut shared: u64 = 0;
    for size in sizes {
        while held.next_if(|one| *one < size).is_some() {}
        if held.next_if_eq(&size).is_some() {
            shared = shared.saturating_add(size);
        }
    }
    shared
}

#[cfg(test)]
mod tests;
