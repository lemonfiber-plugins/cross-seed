//! cross-seed, and the rehearsal instance beside it: each asked over its API, its record
//! read and never written, and heard through the results it posts.
//!
//! A pass that adds is asked of cross-seed; a dry run is asked of the rehearsal instance,
//! which runs the same image on a configuration of its own but saves what it finds instead of
//! adding it, and reaches the torrent client read-only, so a dry run adds nothing to it.
//!
//! A test asks the rehearsal instance too. It searches for an item the torrent client holds;
//! where the client holds nothing, [`own_file`] matches two torrents of a file the core wrote.

pub mod client;
pub mod gate;
pub mod own_file;
pub mod pass;
pub mod record;
pub mod results;
pub mod torrent;
pub mod wiring;

#[cfg(test)]
pub(crate) mod testing;

use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lemonfiber_adapter_kit::endpoint::Endpoint;
use lemonfiber_adapter_kit::guarding::own;
use lemonfiber_adapter_kit::shared::{Shared, SharedName, Unshared};
use lemonfiber_adapter_kit::signing::Judged;
use lemonfiber_ports::http::{Http, Method, Request, Response};
use lemonfiber_ports::instant::Instant;
use lemonfiber_ports::service::{
    Credential, CredentialTaken, CrossSeedAsked, CrossSeedClient, CrossSeedCredentials,
    CrossSeedFileTested, CrossSeedIndexer, CrossSeedIndexers, CrossSeedLink, CrossSeedMatch,
    CrossSeedPass, CrossSeedPaths, CrossSeedStarted, CrossSeedTestFile, CrossSeedTested,
    CrossSeeding, Failure, Handed, IndexerAnswered, IndexerCredential, MatchDecision, MatchedItem,
    CROSS_SEED_TEST_FILE,
};

use self::client::signing::{judged, SigningIn};
use self::client::Torrent;
use self::gate::{secrets, Gate};
use self::own_file::{unmatched, Offered, Rehearsal, Testing};
use self::pass::{Kept, Started, EVERY};
use self::record::{Decided, Record, Unread};
use self::results::{Instance, Outcome, Results};
use self::wiring::{Given, Wiring};

/// What a failure names cross-seed as.
const SERVICE: &str = "cross-seed";

/// The job a pass is.
const SEARCH: &str = "search";

/// The header cross-seed takes its key in.
const KEY_HEADER: &str = "X-Api-Key";

/// The status cross-seed answers a job it will not start with.
const CONFLICT: u16 = 409;

/// What cross-seed answers a job already running with.
const ALREADY_RUNNING: &str = "already running";

/// What cross-seed says of a match it added to the torrent client.
pub const INJECTED: &str = "INJECTED";

/// What cross-seed says of a match it saved instead of adding.
const SAVED: &str = "SAVED";

/// What cross-seed says of a match the torrent client did not take.
const FAILURE: &str = "FAILURE";

/// What a near-miss whose torrent adds files the item does not hold says of it.
const ADDS: &str = "it adds files the item does not hold";

/// The directory cross-seed links each match into, under a folder for its tracker, as
/// its configuration says.
pub const LINK_DIRECTORY: &str = "/data/downloads/cross-seed";

/// The directory the rehearsal saves what it matches in, beneath its configuration directory,
/// as its configuration says.
const OUTPUT: &str = "output";

/// What is said where the pass that was started could not be kept.
const PASS_UNKEPT: &str = "the pass could not be kept";

/// What is said where what cross-seed is handed could not be written.
const HANDED_UNWRITTEN: &str = "what it is handed could not be written";

/// Each reason a file could not be written for that is said.
const UNWRITTEN_FOR: [&str; 4] = [
    "Permission denied",
    "No space left on device",
    "Read-only file system",
    "is a link or not a plain file",
];

/// How long the rehearsal is given to search every indexer for one item.
const SEARCHED_WITHIN: Duration = Duration::from_secs(20);

/// How long the rehearsal, just restarted on what it was handed, is given to answer.
const UP_WITHIN: Duration = Duration::from_secs(15);

/// How often either is looked at until then.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// One of the two cross-seeds.
#[derive(Debug, Clone)]
pub struct Upstream {
    /// Where it answers.
    pub at: String,
    /// Its configuration directory, in the adapter's container.
    pub directory: PathBuf,
}

impl Upstream {
    fn record(&self) -> Record {
        Record::in_directory(&self.directory)
    }
}

/// cross-seed and its rehearsal instance, as the adapter reaches them.
pub struct CrossSeed {
    live: Upstream,
    rehearsal: Upstream,
    configuration: PathBuf,
    data: PathBuf,
    http: Arc<dyn Http>,
    endpoint: Endpoint,
    clients: Arc<SigningIn>,
    offered: Arc<Offered>,
    gate: Arc<Gate>,
    results: Arc<Results>,
    kept: Kept,
    wiring: Wiring,
}

impl CrossSeed {
    /// cross-seed at `live` and its rehearsal at `rehearsal`, each asked through `http`, the
    /// torrent client a test reaches asked through `web`, the adapter's own configuration
    /// directory at `configuration`, the data root mounted read-only at `data`.
    #[must_use]
    pub fn new(
        (http, web): (Arc<dyn Http>, reqwest::Client),
        (live, rehearsal): (Upstream, Upstream),
        configuration: &Path,
        data: &Path,
    ) -> Self {
        let results = Arc::new(Results::kept_in(configuration));
        let clients = Arc::new(SigningIn::over(web));
        let gate = Gate::new(
            Arc::clone(&clients),
            configuration,
            &live.directory,
            Arc::clone(&results),
        );
        Self {
            endpoint: Endpoint::new(Arc::clone(&http), &*live.at, SERVICE),
            live,
            rehearsal,
            configuration: configuration.to_path_buf(),
            data: data.to_path_buf(),
            http,
            clients,
            offered: Arc::default(),
            gate: Arc::new(gate),
            results,
            kept: Kept::in_directory(configuration),
            wiring: Wiring::in_directory(configuration),
        }
    }

    /// Send `method` to `url` with `headers` and `body`; cross-seed unavailable where
    /// nothing answered.
    async fn sent(
        &self,
        method: Method,
        url: String,
        headers: Vec<(String, String)>,
        body: Option<String>,
    ) -> Result<Response, Failure> {
        self.http
            .send(&Request {
                method,
                url,
                headers,
                body,
                pinned: None,
                deadline: None,
            })
            .await
            .map_err(|_| unavailable())
    }

    /// Ask `upstream`'s API at `path` with `body`, presenting the key.
    async fn posted(
        &self,
        upstream: &Upstream,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<Response, Failure> {
        self.sent(
            Method::Post,
            format!("{}{path}", upstream.at),
            self.headers()?,
            Some(body.to_string()),
        )
        .await
    }

    /// The headers cross-seed's API is asked with.
    fn headers(&self) -> Result<Vec<(String, String)>, Failure> {
        Ok(vec![
            (KEY_HEADER.to_owned(), self.key()?),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ])
    }

    /// What the rehearsal is offered while a test runs.
    #[must_use]
    pub fn offered(&self) -> Arc<Offered> {
        Arc::clone(&self.offered)
    }

    /// The way through to the torrent client.
    #[must_use]
    pub fn gate(&self) -> Arc<Gate> {
        Arc::clone(&self.gate)
    }

    /// What cross-seed has posted about its results.
    #[must_use]
    pub fn results(&self) -> Arc<Results> {
        Arc::clone(&self.results)
    }

    /// Whether cross-seed answers.
    pub async fn answers(&self) -> bool {
        self.pings(&self.live).await
    }

    /// Whether `upstream` answers.
    async fn pings(&self, upstream: &Upstream) -> bool {
        self.sent(
            Method::Get,
            format!("{}/api/ping", upstream.at),
            Vec::new(),
            None,
        )
        .await
        .is_ok_and(|answer| (200..300).contains(&answer.status))
    }

    /// The upstream a pass that is a dry run or not is asked of.
    fn of(&self, dry_run: bool) -> (&Upstream, Instance) {
        if dry_run {
            (&self.rehearsal, Instance::Rehearsal)
        } else {
            (&self.live, Instance::Live)
        }
    }

    /// A refusal of `what`, which could not be written for `why`, by the reasons a person can act
    /// on.
    fn unwritten(&self, what: &'static str, why: &Unshared) -> Failure {
        self.endpoint
            .refused_for(what, &why.to_string(), &UNWRITTEN_FOR)
    }

    /// The key cross-seed answers its API to, as the core last wrote it.
    fn key(&self) -> Result<String, Failure> {
        lemonfiber_adapter_kit::upstream_in(&self.configuration)
            .ok()
            .and_then(|parts| parts.get(crate::adapter::API_KEY).cloned())
            .ok_or_else(|| Failure::Unauthorised {
                service: SERVICE.to_owned(),
            })
    }

    /// The pass kept, ended where `upstream`'s record says it did, kept so once it has.
    async fn kept_pass(&self) -> Result<Option<Started>, Failure> {
        let Some(kept) = self.kept.read().await else {
            return Ok(None);
        };
        let (upstream, _) = self.of(kept.dry_run);
        let read = kept.read_against(upstream.record().last_run(SEARCH).map_err(unread)?, now());
        if read != kept {
            self.kept
                .write(read)
                .await
                .map_err(|why| self.unwritten(PASS_UNKEPT, &why))?;
        }
        Ok(Some(read))
    }

    /// The pass kept, awaited where it only just started, its record read every [`EVERY`]
    /// until it ended or is awaited no longer.
    async fn awaited_pass(&self) -> Result<Option<Started>, Failure> {
        let mut read = self.kept_pass().await?;
        let mut left = read.map_or(Duration::ZERO, |pass| pass.awaited(now()));
        while !left.is_zero() && read.is_some_and(|pass| pass.ended.is_none()) {
            tokio::time::sleep(EVERY).await;
            left = left.saturating_sub(EVERY);
            read = self.kept_pass().await?;
        }
        Ok(read)
    }

    /// Wait until the rehearsal answers.
    async fn rehearsal_up(&self) -> Result<(), Failure> {
        let mut left = UP_WITHIN;
        while !self.pings(&self.rehearsal).await {
            if left.is_zero() {
                return Err(unavailable());
            }
            tokio::time::sleep(LOOK_EVERY).await;
            left = left.saturating_sub(LOOK_EVERY);
        }
        Ok(())
    }

    /// What the rehearsal answers asked to search every indexer for `item` at once, however
    /// recently it was.
    async fn asked_for(&self, item: &Torrent) -> Result<Response, Failure> {
        self.posted(
            &self.rehearsal,
            "/api/webhook",
            &serde_json::json!({
                "infoHash": item.info_hash,
                "ignoreExcludeRecentSearch": true,
                "ignoreExcludeOlder": true,
                "includeSingleEpisodes": true,
                "includeNonVideos": true,
            }),
        )
        .await
    }

    /// Whether an indexer answers the rehearsal a torrent of `item`'s data, in the search
    /// asked for at `since`: the indexer, or none where none did in time.
    async fn found(&self, item: &Torrent, since: i64) -> Result<Option<String>, Failure> {
        let record = self.rehearsal.record();
        let mut left = SEARCHED_WITHIN;
        loop {
            let searched = record.searched(&item.info_hash, since).map_err(unread)?;
            let found = record.answered(&item.info_hash, since).map_err(unread)?;
            if let Some(guid) = found {
                return Ok(Some(host(&guid)));
            }
            if searched || left.is_zero() {
                return Ok(None);
            }
            tokio::time::sleep(LOOK_EVERY).await;
            left = left.saturating_sub(LOOK_EVERY);
        }
    }

    /// The device a path as cross-seed sees it is on, in the adapter's container, where it
    /// lies under the data root both mount at the same place.
    fn device(&self, path: &str) -> Option<u64> {
        let beneath = Path::new(path).strip_prefix(crate::adapter::DATA).ok()?;
        let held = std::fs::symlink_metadata(self.data.join(beneath)).ok()?;
        Some(held.dev())
    }

    /// What was decided for one decision cross-seed recorded, or none where it is no match
    /// the contract reports.
    fn decided(&self, instance: Instance, dry_run: bool, one: &Decided) -> Option<CrossSeedMatch> {
        let outcome = one
            .info_hash
            .as_deref()
            .and_then(|info_hash| self.results.of(instance, info_hash));
        let tracker = outcome
            .as_ref()
            .map_or_else(|| host(&one.guid), |outcome| outcome.tracker.clone());
        let decision = match one.decision.as_str() {
            "MATCH" => self.matched(dry_run, outcome.as_ref())?,
            "MATCH_SIZE_ONLY" => MatchDecision::NearMiss {
                difference: "its files are the item's sizes under other names or folders"
                    .to_owned(),
            },
            "MATCH_PARTIAL" => MatchDecision::NearMiss {
                difference: self.compared(instance, one).map_or_else(
                    || ADDS.to_owned(),
                    |compared| format!("{ADDS}: {}", compared.missing.join(", ")),
                ),
            },
            "PARTIAL_SIZE_MISMATCH" => {
                let compared = self.compared(instance, one)?;
                if !compared.holds_any {
                    return None;
                }
                MatchDecision::Partial {
                    missing: compared.missing,
                }
            }
            "FILE_TREE_MISMATCH" => MatchDecision::NearMiss {
                difference: "its files are laid out apart from the item's".to_owned(),
            },
            "SAME_INFO_HASH" | "INFO_HASH_ALREADY_EXISTS" => MatchDecision::Skipped {
                why: "the torrent client seeds it already".to_owned(),
            },
            "BLOCKED_RELEASE" => MatchDecision::Skipped {
                why: "the block list excludes it".to_owned(),
            },
            _ => return None,
        };
        Some(CrossSeedMatch { tracker, decision })
    }

    /// What was decided for a match of the item's data, by what cross-seed posted of it.
    fn matched(&self, dry_run: bool, outcome: Option<&Outcome>) -> Option<MatchDecision> {
        match outcome.map(|outcome| outcome.result.as_str()) {
            Some(INJECTED) => outcome.map(|outcome| MatchDecision::Added {
                link: linked(outcome),
                kind: CrossSeedLink::Hardlink,
            }),
            Some(SAVED) => Some(MatchDecision::WouldAdd),
            Some(FAILURE) => outcome.and_then(|outcome| {
                if self.results.is_doubled(&outcome.info_hash) {
                    let why = gate::DOUBLED.to_owned();
                    return Some(MatchDecision::Skipped { why });
                }
                self.refused(outcome)
            }),
            _ if dry_run => Some(MatchDecision::WouldAdd),
            _ => None,
        }
    }

    /// A match the torrent client did not take, refused where its source and its link are
    /// on two filesystems.
    fn refused(&self, outcome: &Outcome) -> Option<MatchDecision> {
        let source = outcome.path.clone()?;
        let link = linked(outcome);
        let from = self.device(&source)?;
        let into = Path::new(&link)
            .ancestors()
            .skip(1)
            .find_map(|at| self.device(&at.to_string_lossy()))?;
        (from != into).then_some(MatchDecision::Refused { source, link })
    }

    /// How the files the candidate of `one` describes, as cross-seed cached it, compare
    /// with those the item holds; none where either cannot be read.
    fn compared(&self, instance: Instance, one: &Decided) -> Option<torrent::Compared> {
        let (upstream, _) = self.of(instance == Instance::Rehearsal);
        let cached = upstream
            .directory
            .join("torrent_cache")
            .join(format!("{}.cached.torrent", one.info_hash.as_deref()?));
        let described = torrent::files(&std::fs::read(cached).ok()?)?;
        let held = upstream.record().held(&one.item).ok()??;
        Some(torrent::compared(&described, &held.files))
    }

    /// What was last handed, changed by `change`, told each instance: unchanged where each
    /// already holds it and cross-seed runs with it, and otherwise in force once each
    /// restarts, and on a dry run written nowhere. The rehearsal is started again before
    /// cross-seed, so a cross-seed running with it owes neither a restart.
    async fn handing(
        &self,
        dry_run: bool,
        change: impl FnOnce(&mut Given),
    ) -> Result<Handed, Failure> {
        let mut given = self.wiring.given().await;
        change(&mut given);
        let unwritten = |why: Unshared| self.unwritten(HANDED_UNWRITTEN, &why);
        if !dry_run {
            secrets::made(&self.configuration)
                .await
                .map_err(unwritten)?;
        }
        let (mut told, mut owed) = (Vec::new(), false);
        for (upstream, instance) in [
            (&self.live, Instance::Live),
            (&self.rehearsal, Instance::Rehearsal),
        ] {
            let secret = secrets::of(&self.configuration, instance).unwrap_or_default();
            let webhook = self
                .results
                .path_for(instance)
                .map(|path| format!("{}{path}", crate::adapter::REACHED_AT));
            let text =
                wiring::rendered(&given, instance, &secret, webhook.as_deref()).map_err(refused)?;
            let held = tokio::fs::read(upstream.directory.join(wiring::FILE))
                .await
                .ok();
            if held.as_deref() != Some(text.as_slice()) {
                told.push((&upstream.directory, text));
            } else if instance == Instance::Live {
                owed = !wiring::runs_with(&upstream.directory, &text).await;
            }
        }
        let handed = if told.is_empty() && !owed {
            Handed::Unchanged
        } else {
            Handed::OnRestart
        };
        if dry_run {
            return Ok(handed);
        }
        for (directory, text) in &told {
            let name = SharedName::new(wiring::FILE).map_err(unwritten)?;
            Shared::at(directory)
                .write(&name, text.clone(), wiring::KEPT)
                .await
                .map_err(unwritten)?;
        }
        self.wiring.keep(&given).await.map_err(unwritten)?;
        Ok(handed)
    }

    /// Whether the torrent client last handed takes its credential, signed in to as
    /// cross-seed signs in to it.
    async fn signed_in(&self) -> CredentialTaken {
        let refused = |why: &str| CredentialTaken::Refused {
            why: why.to_owned(),
        };
        let Some(client) = self.wiring.given().await.client else {
            return refused("no torrent client is handed to it");
        };
        let Credential::UserPass { username, password } = &client.credential else {
            return refused("it signs in to the torrent client with a username and password");
        };
        let origin = format!("http://{}:{}", client.host, client.port);
        let asked = if client.protocol.0 == wiring::TRANSMISSION {
            let pair = format!("{username}:{password}");
            self.sent(
                Method::Post,
                format!("{origin}{}", wiring::TRANSMISSION_RPC),
                vec![(
                    "Authorization".to_owned(),
                    format!("Basic {}", STANDARD.encode(pair)),
                )],
                None,
            )
            .await
            .map(|answer| match answer.status {
                409 | 200..=299 => CredentialTaken::Accepted,
                401 => refused("it refused the username and password"),
                status => refused(&format!("it answered {status}")),
            })
        } else {
            let form = form(&[("username", username), ("password", password)]);
            let login = self.sent(
                Method::Post,
                format!("{origin}/api/v2/auth/login"),
                vec![(
                    "Content-Type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned(),
                )],
                Some(form),
            );
            let presented = self
                .clients
                .presenting((username, password), login, |answer| {
                    answer
                        .as_ref()
                        .map_or(Judged::Away, |answer| judged(answer.status, takes(answer)))
                })
                .await;
            let answered = match presented {
                Ok(answered) => answered,
                Err(why) => return refused(why),
            };
            answered.map(|answer| match (answer.status, answer.body.trim()) {
                (204, _) | (200, "Ok.") => CredentialTaken::Accepted,
                (200, _) => refused("it refused the username and password"),
                (status, _) => refused(&format!("it answered {status}")),
            })
        };
        asked.unwrap_or_else(|_| refused("it did not answer"))
    }

    /// The directory the core's own file at `path` is in, as cross-seed sees it, and what it
    /// holds, or why it cannot be tested with: any other file is refused.
    async fn own_file(&self, path: &str) -> Result<(String, Vec<u8>), String> {
        let at = Path::new(path);
        let directory = at.parent().unwrap_or(at);
        let beneath = directory.strip_prefix(crate::adapter::DATA).ok();
        let plain = |beneath: &&Path| {
            beneath
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        };
        let (Some(beneath), true) = (
            beneath.filter(plain),
            at.file_name() == Some(CROSS_SEED_TEST_FILE.as_ref()),
        ) else {
            return Err("it is not the file lemonfiber tests with".to_owned());
        };
        let held = self.data.join(beneath).join(CROSS_SEED_TEST_FILE);
        let regular = tokio::fs::symlink_metadata(&held)
            .await
            .is_ok_and(|held| held.is_file() && held.len() <= own_file::LARGEST as u64);
        if !regular {
            return Err("the file to test with is not there to read".to_owned());
        }
        let contents = tokio::fs::read(&held)
            .await
            .map_err(|why| format!("the file to test with could not be read: {}", why.kind()))?;
        Ok((directory.display().to_string(), contents))
    }

    /// Whether the indexer at `url` takes `key`: it answers its capabilities when asked with
    /// it.
    async fn taken(&self, url: &str, key: &str) -> CredentialTaken {
        let Ok(asked) = reqwest::Url::parse_with_params(url, [("t", "caps"), ("apikey", key)])
        else {
            return CredentialTaken::Refused {
                why: "its address is not one".to_owned(),
            };
        };
        let answered = self.sent(Method::Get, asked.into(), Vec::new(), None).await;
        match answered.map(|answer| answer.status) {
            Ok(status) if (200..300).contains(&status) => CredentialTaken::Accepted,
            Ok(status) => CredentialTaken::Refused {
                why: format!("it answered {status}"),
            },
            Err(_) => CredentialTaken::Refused {
                why: "it did not answer".to_owned(),
            },
        }
    }
}

#[async_trait]
impl CrossSeeding for CrossSeed {
    async fn paths(&self) -> Result<CrossSeedPaths, Failure> {
        let sources = self.live.record().save_paths().map_err(unread)?;
        Ok(CrossSeedPaths {
            link_directory: LINK_DIRECTORY.to_owned(),
            sources,
        })
    }

    async fn search(&self, asked: CrossSeedAsked) -> Result<CrossSeedStarted, Failure> {
        let (upstream, _) = self.of(asked.dry_run);
        let before = upstream.record().last_run(SEARCH).map_err(unread)?;
        let answer = self
            .posted(upstream, "/api/job", &serde_json::json!({ "name": SEARCH }))
            .await?;
        if answer.status == CONFLICT && answer.body.contains(ALREADY_RUNNING) {
            return Ok(CrossSeedStarted::Busy);
        }
        if !(200..300).contains(&answer.status) {
            return Err(answered(answer.status, &answer.body));
        }
        self.kept
            .write(Started {
                started: now(),
                dry_run: asked.dry_run,
                before,
                ended: None,
            })
            .await
            .map_err(|why| self.unwritten(PASS_UNKEPT, &why))?;
        Ok(CrossSeedStarted::Started)
    }

    async fn pass(&self) -> Result<Option<CrossSeedPass>, Failure> {
        let Some(kept) = self.awaited_pass().await? else {
            return Ok(None);
        };
        let (upstream, _) = self.of(kept.dry_run);
        let indexers = upstream
            .record()
            .indexers()
            .map_err(unread)?
            .into_iter()
            .map(|indexer| CrossSeedIndexer {
                name: indexer.name,
                answered: match indexer.status {
                    Some(why) if !why.is_empty() && why != "OK" => IndexerAnswered::Failed { why },
                    _ => IndexerAnswered::Answered,
                },
            })
            .collect();
        Ok(Some(CrossSeedPass {
            started: instant(kept.started),
            ended: kept.ended.map(instant),
            dry_run: kept.dry_run,
            indexers,
        }))
    }

    async fn matches(&self) -> Result<Vec<MatchedItem>, Failure> {
        let Some(kept) = self.kept_pass().await? else {
            return Ok(Vec::new());
        };
        let (upstream, instance) = self.of(kept.dry_run);
        let decided = upstream
            .record()
            .decided_since(kept.started.saturating_mul(1000))
            .map_err(unread)?;
        let mut items: Vec<MatchedItem> = Vec::new();
        for one in decided
            .iter()
            .filter(|one| one.item != CROSS_SEED_TEST_FILE)
        {
            let Some(decision) = self.decided(instance, kept.dry_run, one) else {
                continue;
            };
            match items.iter_mut().find(|item| item.item == one.item) {
                Some(item) => item.matches.push(decision),
                None => items.push(MatchedItem {
                    item: one.item.clone(),
                    matches: vec![decision],
                }),
            }
        }
        Ok(items)
    }

    async fn credentials(&self) -> Result<CrossSeedCredentials, Failure> {
        let handed = self.wiring.given().await.indexers.unwrap_or_default();
        let mut indexers = Vec::new();
        for indexer in self.live.record().indexers().map_err(unread)? {
            let named = handed
                .iter()
                .find(|feed| wiring::feed_at(feed).as_ref() == Some(&indexer.url));
            indexers.push(IndexerCredential {
                credential: self.taken(&indexer.url, &indexer.key).await,
                name: named.map_or(indexer.name, |feed| feed.name.clone()),
            });
        }
        Ok(CrossSeedCredentials {
            client: self.signed_in().await,
            indexers,
        })
    }

    async fn test_match(&self, turn: u32) -> Result<CrossSeedTested, Failure> {
        let Some(client) = self.wiring.given().await.client else {
            return Ok(CrossSeedTested::NothingHeld);
        };
        let held = match self.clients.signed_in(&client).await {
            Ok(mut client) => client.held().await,
            Err(why) => Err(why),
        };
        let held = match held {
            Ok(held) => held,
            Err(why) => return Ok(CrossSeedTested::Unsearched { why }),
        };
        let Some(item) = picked(held, turn) else {
            return Ok(CrossSeedTested::NothingHeld);
        };
        let unsearched = |why: &Failure| {
            Ok(CrossSeedTested::Unsearched {
                why: why.to_string(),
            })
        };
        if let Err(why) = self.key() {
            return unsearched(&why);
        }
        if let Err(why) = self.rehearsal_up().await {
            return unsearched(&why);
        }
        let since = now().saturating_mul(1000);
        let taken = self.asked_for(&item).await?;
        if !(200..300).contains(&taken.status) {
            return Ok(CrossSeedTested::Unsearched {
                why: format!("cross-seed's rehearsal answered {}", taken.status),
            });
        }
        let found = self.found(&item, since).await?;
        Ok(match found {
            Some(indexer) => CrossSeedTested::Matched {
                item: item.name,
                indexer,
                directory: item.directory,
            },
            None => CrossSeedTested::Unmatched { item: item.name },
        })
    }

    async fn test_file(&self, file: &CrossSeedTestFile) -> Result<CrossSeedFileTested, Failure> {
        let Some(client) = self.wiring.given().await.client else {
            return Ok(unmatched("no torrent client is handed to it", None));
        };
        let (directory, contents) = match self.own_file(&file.path).await {
            Ok(read) => read,
            Err(why) => return Ok(unmatched(&why, None)),
        };
        let headers = match self.headers() {
            Ok(headers) => headers,
            Err(why) => return Ok(unmatched(&why.to_string(), None)),
        };
        if let Err(why) = self.rehearsal_up().await {
            return Ok(unmatched(&why.to_string(), None));
        }
        let testing = Testing {
            http: Arc::clone(&self.http),
            clients: Arc::clone(&self.clients),
            client,
            rehearsal: Rehearsal {
                at: self.rehearsal.at.clone(),
                output: self.rehearsal.directory.join(OUTPUT),
                headers,
            },
            offered: Arc::clone(&self.offered),
            contents,
            directory,
        };
        let tested = lemonfiber_adapter_kit::spawned(testing.run()).await;
        Ok(tested.unwrap_or_else(|_| unmatched("the test ended before it was done", None)))
    }

    async fn use_client(&self, given: &CrossSeedClient) -> Result<Handed, Failure> {
        wiring::client_url(given).map_err(refused)?;
        let client = CrossSeedClient {
            dry_run: false,
            ..given.clone()
        };
        let before = self.wiring.given().await.client;
        let is_another = before.is_some_and(|before| before != client);
        let handed = self
            .handing(given.dry_run, |handed| handed.client = Some(client))
            .await?;
        if is_another && !given.dry_run {
            self.results.none_doubled().await;
        }
        Ok(handed)
    }

    async fn use_indexers(&self, given: &CrossSeedIndexers) -> Result<Handed, Failure> {
        let indexers = given.indexers.clone();
        self.handing(given.dry_run, |handed| handed.indexers = Some(indexers))
            .await
    }
}

/// The item of `held` a test searches for at `turn`, the largest first and round again once
/// each was: one that is whole, no match cross-seed linked and no test's own torrent.
fn picked(held: Vec<Torrent>, turn: u32) -> Option<Torrent> {
    let mut items: Vec<Torrent> = held
        .into_iter()
        .filter(|one| {
            one.complete
                && one.name != CROSS_SEED_TEST_FILE
                && !Path::new(&one.directory).starts_with(LINK_DIRECTORY)
        })
        .collect();
    items.sort_by_key(|one| std::cmp::Reverse(one.size));
    let at = usize::try_from(turn).ok()?.checked_rem(items.len())?;
    items.into_iter().nth(at)
}

/// Where cross-seed links a match: under the link directory, in a folder for its tracker,
/// named as the match is.
fn linked(outcome: &Outcome) -> String {
    format!("{LINK_DIRECTORY}/{}/{}", outcome.tracker, outcome.name)
}

/// The host a download link names, or the link where it names none.
fn host(guid: &str) -> String {
    reqwest::Url::parse(guid)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| guid.to_owned())
}

/// Now, in whole Unix seconds.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// `seconds` since the Unix epoch as an instant, the epoch where it is before it.
fn instant(seconds: i64) -> Instant {
    Instant::from_seconds(u64::try_from(seconds).unwrap_or_default())
}

/// Whether qBittorrent answering a sign-in with `answer` takes the account.
fn takes(answer: &Response) -> bool {
    matches!((answer.status, answer.body.trim()), (204, _) | (200, "Ok."))
}

/// `pairs` as a form body is encoded.
fn form(pairs: &[(&str, &str)]) -> String {
    reqwest::Url::parse_with_params("http://form.invalid/", pairs)
        .ok()
        .and_then(|encoded| encoded.query().map(str::to_owned))
        .unwrap_or_default()
}

/// What cross-seed answering `status`, saying `said`, comes to.
fn answered(status: u16, said: &str) -> Failure {
    match status {
        401 | 403 => Failure::Unauthorised {
            service: SERVICE.to_owned(),
        },
        404 => refused("its search job is turned off"),
        _ if said.is_empty() => refusing(format!("it answered {status}")),
        _ => refusing(said.to_owned()),
    }
}

/// A refusal for `why`, in the adapter's own words.
fn refused(why: &'static str) -> Failure {
    refusing(own(why))
}

/// A refusal saying `detail`.
fn refusing(detail: String) -> Failure {
    Failure::Refused {
        service: SERVICE.to_owned(),
        detail,
    }
}

/// cross-seed not answering.
fn unavailable() -> Failure {
    Failure::Unavailable {
        service: SERVICE.to_owned(),
    }
}

/// A record that could not be read: one that cannot be opened read-only is a cross-seed
/// that is not running.
fn unread(why: Unread) -> Failure {
    match why {
        Unread::Closed => unavailable(),
        Unread::Failed(why) => {
            let code = why.sqlite_error_code();
            eprintln!("cross-seed-adapter: cross-seed's record could not be read: {code:?}");
            refused("its record could not be read")
        }
    }
}

#[cfg(test)]
mod tests;
