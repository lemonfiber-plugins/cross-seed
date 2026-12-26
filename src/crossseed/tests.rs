use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use lemonfiber_fixtures::http::{Answer, Fake};
use lemonfiber_ports::http::{Http, Method};
use lemonfiber_ports::instant::Instant;
use lemonfiber_ports::service::{
    CredentialTaken, CrossSeedAsked, CrossSeedLink, CrossSeedMatch, CrossSeedStarted,
    CrossSeeding as _, Failure, IndexerAnswered, IndexerCredential, MatchDecision, MatchedItem,
};
use serde_json::json;

use super::pass::{Kept, Started, AWAITED, EVERY};
use super::testing::{seeded, Directory};
use super::{now, CrossSeed, Upstream, LINK_DIRECTORY};

mod handing;

/// When the pinned cross-seed recorded its search job last ran, in the record it wrote.
const SEARCHED: i64 = 1_797_185_627_118;

/// A time every decision a test seeds was last seen at, after any pass a test starts.
const LATER: i64 = 9_999_999_999_999;

const KEY: &str = "0123456789abcdef0123456789abcdef";

/// The upstream's credential as the core writes it, in `directory`.
fn credential(directory: &Path) {
    let written = json!({ "api_key": KEY, "token": "t" }).to_string();
    assert!(std::fs::write(directory.join("upstream.json"), written).is_ok());
}

fn crossseed(http: Arc<dyn Http>, directory: &Path, data: &Path) -> CrossSeed {
    let upstream = |at: &str| Upstream {
        at: at.to_owned(),
        directory: directory.to_path_buf(),
    };
    CrossSeed::new(
        http,
        (
            upstream("http://cross-seed:2468"),
            upstream("http://cross-seed-rehearsal:2468"),
        ),
        directory,
        data,
    )
}

fn read_only(directory: &Path) {
    let made = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o500));
    assert!(made.is_ok());
}

fn writable(directory: &Path) {
    let made = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
    assert!(made.is_ok());
}

async fn kept(directory: &Path, pass: Started) {
    assert!(Kept::in_directory(directory).write(pass).await.is_ok());
}

fn refusal(failure: Result<impl std::fmt::Debug, Failure>) -> String {
    match failure {
        Err(Failure::Refused { detail, .. }) => detail,
        other => format!("not a refusal: {other:?}"),
    }
}

#[tokio::test]
async fn a_pass_is_asked_of_cross_seed_with_its_key_and_kept_from_when_its_record_last_ran() {
    let (directory, _written) = Directory::running("search-live");
    credential(&directory.0);
    let fake = Fake::always(Answer::reply(200, "search: running ahead of schedule"));
    let crossseed = crossseed(fake.clone(), &directory.0, &directory.0);

    let started = crossseed.search(CrossSeedAsked { dry_run: false }).await;

    assert_eq!(started.ok(), Some(CrossSeedStarted::Started));
    let asked = fake.requests();
    assert_eq!(
        asked
            .iter()
            .map(|one| (one.method, one.url.as_str(), one.body.as_deref()))
            .collect::<Vec<_>>(),
        vec![(
            Method::Post,
            "http://cross-seed:2468/api/job",
            Some(r#"{"name":"search"}"#)
        )]
    );
    assert!(asked.iter().all(|one| one
        .headers
        .contains(&("X-Api-Key".to_owned(), KEY.to_owned()))));
    let pass = Kept::in_directory(&directory.0).read().await;
    assert_eq!(
        pass.map(|pass| (pass.dry_run, pass.before, pass.ended)),
        Some((false, Some(SEARCHED), None))
    );
}

#[tokio::test]
async fn a_dry_run_is_asked_of_the_rehearsal_beside_it_and_nothing_of_cross_seed() {
    let (directory, _written) = Directory::running("search-dry");
    credential(&directory.0);
    let fake = Fake::always(Answer::reply(200, "search: running ahead of schedule"));
    let crossseed = crossseed(fake.clone(), &directory.0, &directory.0);

    let started = crossseed.search(CrossSeedAsked { dry_run: true }).await;

    assert_eq!(started.ok(), Some(CrossSeedStarted::Started));
    assert!(fake.asked_for("http://cross-seed-rehearsal:2468/api/job"));
    assert!(fake
        .requests()
        .iter()
        .all(|asked| asked.url.starts_with("http://cross-seed-rehearsal:2468/")));
    let pass = Kept::in_directory(&directory.0).read().await;
    assert_eq!(pass.map(|pass| pass.dry_run), Some(true));
}

#[tokio::test]
async fn a_pass_running_already_is_busy_and_one_cross_seed_will_not_start_is_refused() {
    let (directory, _written) = Directory::running("search-refused");
    credential(&directory.0);
    let answered = |answer: Answer| crossseed(Fake::always(answer), &directory.0, &directory.0);
    let asked = CrossSeedAsked { dry_run: false };

    assert_eq!(
        answered(Answer::reply(409, "search: already running"))
            .search(asked)
            .await
            .ok(),
        Some(CrossSeedStarted::Busy)
    );
    let ahead = "search: not eligible to run ahead of schedule";
    assert_eq!(
        refusal(answered(Answer::reply(409, ahead)).search(asked).await),
        ahead
    );
    assert_eq!(
        refusal(answered(Answer::reply(404, "")).search(asked).await),
        "its search job is turned off"
    );
    assert_eq!(
        refusal(answered(Answer::reply(500, "")).search(asked).await),
        "it answered 500"
    );
    assert!(matches!(
        answered(Answer::reply(401, "")).search(asked).await,
        Err(Failure::Unauthorised { .. })
    ));
    assert!(matches!(
        answered(Answer::unreached("refused")).search(asked).await,
        Err(Failure::Unavailable { .. })
    ));
    assert_eq!(Kept::in_directory(&directory.0).read().await, None);
}

#[tokio::test]
async fn a_pass_is_not_asked_without_the_key_or_of_a_cross_seed_that_is_not_running() {
    let (directory, _written) = Directory::running("search-unasked");
    let stopped = Directory::new("search-stopped");
    credential(&stopped.0);
    let fake = Fake::always(Answer::reply(200, ""));

    assert!(matches!(
        crossseed(fake.clone(), &directory.0, &directory.0)
            .search(CrossSeedAsked::default())
            .await,
        Err(Failure::Unauthorised { .. })
    ));
    assert!(matches!(
        crossseed(fake.clone(), &stopped.0, &stopped.0)
            .search(CrossSeedAsked::default())
            .await,
        Err(Failure::Unavailable { .. })
    ));
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn a_pass_that_cannot_be_kept_is_refused() {
    let (directory, _written) = Directory::running("search-unkept");
    credential(&directory.0);
    read_only(&directory.0);
    let crossseed = crossseed(
        Fake::always(Answer::reply(200, "")),
        &directory.0,
        &directory.0,
    );

    let started = crossseed.search(CrossSeedAsked::default()).await;
    writable(&directory.0);

    assert!(matches!(started, Err(Failure::Refused { .. })));
}

#[tokio::test]
async fn no_pass_is_answered_before_one_is_started() {
    let (directory, _written) = Directory::running("pass-none");
    let crossseed = crossseed(Fake::silent(), &directory.0, &directory.0);

    assert_eq!(crossseed.pass().await.ok(), Some(None));
    assert_eq!(crossseed.matches().await.ok(), Some(Vec::new()));
}

#[tokio::test]
async fn a_pass_runs_until_the_record_says_the_job_ran_and_names_how_each_indexer_answered() {
    let (directory, written) = Directory::running("pass-ends");
    seeded(
        written.as_ref(),
        "INSERT INTO indexer (url, apikey, active, status, name) VALUES
           ('http://a.example/api', 'k', 1, 'OK', 'A'),
           ('http://b.example/api', 'k', 1, '', 'B'),
           ('http://c.example/api', 'k', 1, 'RATE_LIMITED', 'C');",
    );
    let started = Started {
        started: 1_800_000_000,
        dry_run: false,
        before: Some(SEARCHED),
        ended: None,
    };
    kept(&directory.0, started).await;
    let crossseed = crossseed(Fake::silent(), &directory.0, &directory.0);

    let running = crossseed.pass().await.ok().flatten();
    assert_eq!(
        running
            .as_ref()
            .map(|pass| (pass.started, pass.ended, pass.dry_run)),
        Some((Instant::from_seconds(1_800_000_000), None, false))
    );
    assert_eq!(
        running.map(|pass| pass
            .indexers
            .into_iter()
            .map(|one| one.answered)
            .collect::<Vec<_>>()),
        Some(vec![
            IndexerAnswered::Answered,
            IndexerAnswered::Answered,
            IndexerAnswered::Answered,
            IndexerAnswered::Failed {
                why: "RATE_LIMITED".to_owned()
            },
        ])
    );

    seeded(
        written.as_ref(),
        "UPDATE job_log SET last_run = 1800000000000 WHERE name = 'search';",
    );
    let ended = crossseed.pass().await.ok().flatten();
    assert!(ended.and_then(|pass| pass.ended).is_some());
    let kept = Kept::in_directory(&directory.0).read().await;
    assert!(kept.and_then(|pass| pass.ended).is_some());
}

/// A pass that started just now, before the record's search job ran again.
fn just_started() -> Started {
    Started {
        started: now(),
        dry_run: false,
        before: Some(SEARCHED),
        ended: None,
    }
}

#[tokio::test(start_paused = true)]
async fn a_pass_that_just_started_is_awaited_until_the_record_says_the_job_ran() {
    let (directory, written) = Directory::running("pass-awaited");
    kept(&directory.0, just_started()).await;
    let crossseed = crossseed_at(&directory.0);
    let asked = tokio::time::Instant::now();

    let (pass, ()) = tokio::join!(crossseed.pass(), async {
        tokio::time::sleep(EVERY * 5 / 2).await;
        seeded(
            written.as_ref(),
            "UPDATE job_log SET last_run = 1800000000000 WHERE name = 'search';",
        );
    });

    assert!(pass.ok().flatten().and_then(|pass| pass.ended).is_some());
    let waited = asked.elapsed();
    assert!(waited >= EVERY * 3 && waited < EVERY * 4, "{waited:?}");
}

#[tokio::test(start_paused = true)]
async fn a_pass_that_just_started_and_goes_on_is_answered_as_running_once_awaited() {
    let (directory, _written) = Directory::running("pass-goes-on");
    kept(&directory.0, just_started()).await;
    let crossseed = crossseed_at(&directory.0);
    let asked = tokio::time::Instant::now();

    let pass = crossseed.pass().await.ok().flatten();

    assert_eq!(pass.map(|pass| pass.ended), Some(None));
    let waited = asked.elapsed();
    let second = Duration::from_secs(1);
    assert!(
        waited + second * 2 > AWAITED && waited < AWAITED + second,
        "{waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pass_that_started_a_while_ago_is_answered_at_once() {
    let (directory, _written) = Directory::running("pass-long-running");
    let started = Started {
        started: now() - 60,
        ..just_started()
    };
    kept(&directory.0, started).await;
    let asked = tokio::time::Instant::now();

    let pass = crossseed_at(&directory.0).pass().await.ok().flatten();

    assert_eq!(pass.map(|pass| pass.ended), Some(None));
    assert!(asked.elapsed() < EVERY);
}

#[tokio::test]
async fn a_pass_whose_end_cannot_be_kept_is_refused_and_one_of_a_stopped_cross_seed_unavailable() {
    let (directory, _written) = Directory::running("pass-unkept");
    kept(
        &directory.0,
        Started {
            started: 1_800_000_000,
            dry_run: false,
            before: Some(1),
            ended: None,
        },
    )
    .await;
    read_only(&directory.0);
    let crossseed = crossseed(Fake::silent(), &directory.0, &directory.0);

    let answered = crossseed.pass().await;
    writable(&directory.0);
    assert!(matches!(answered, Err(Failure::Refused { .. })));

    let stopped = Directory::new("pass-stopped");
    kept(&stopped.0, PASS).await;
    let stopped = crossseed_at(&stopped.0);
    assert!(matches!(
        stopped.pass().await,
        Err(Failure::Unavailable { .. })
    ));
}

fn crossseed_at(directory: &Path) -> CrossSeed {
    crossseed(Fake::silent(), directory, directory)
}

/// A pass started before any decision a test seeds was last seen.
const PASS: Started = Started {
    started: 1_800_000_000,
    dry_run: false,
    before: None,
    ended: None,
};

/// The outcomes cross-seed posted, kept as the adapter keeps them.
fn posted(directory: &Path, instance: &str, outcomes: &serde_json::Value) {
    let written = std::fs::write(
        directory.join(format!("results-{instance}.json")),
        outcomes.to_string(),
    );
    assert!(written.is_ok());
}

fn outcome(info_hash: &str, tracker: &str, result: &str, path: Option<&str>) -> serde_json::Value {
    json!({
        "info_hash": info_hash,
        "tracker": tracker,
        "name": "Film.2024",
        "result": result,
        "path": path,
        "searchee": "cc",
    })
}

#[tokio::test]
async fn each_match_of_the_pass_is_reported_by_its_item_with_what_was_decided() {
    let (directory, written) = Directory::running("matches-live");
    let data = Directory::new("matches-data");
    assert!(std::fs::create_dir_all(data.0.join("downloads/complete")).is_ok());
    assert!(std::fs::write(data.0.join("downloads/complete/Film.2024"), b"film").is_ok());
    seeded(
        written.as_ref(),
        &format!(
            "INSERT INTO searchee (id, name) VALUES (1, 'Film.2024'), (2, 'Show.S01');
             INSERT INTO decision (searchee_id, guid, info_hash, decision, last_seen) VALUES
               (1, 'https://one.example/dl/1', 'a1', 'MATCH', {LATER}),
               (1, 'https://two.example/dl/2', 'a2', 'MATCH_SIZE_ONLY', {LATER}),
               (1, 'https://three.example/dl/3', 'a3', 'MATCH', {LATER}),
               (1, 'https://four.example/dl/4', 'a4', 'MATCH', {LATER}),
               (1, 'https://five.example/dl/5', 'a5', 'MATCH', {LATER}),
               (1, 'https://six.example/dl/6', 'a6', 'TORRENT_SOMETHING', {LATER}),
               (2, 'https://seven.example/dl/7', 'a7', 'FILE_TREE_MISMATCH', {LATER}),
               (2, 'not a link', 'a8', 'INFO_HASH_ALREADY_EXISTS', {LATER}),
               (2, 'https://nine.example/dl/9', NULL, 'BLOCKED_RELEASE', {LATER}),
               (2, 'https://ten.example/dl/10', 'b0', 'SIZE_MISMATCH', {LATER}),
               (2, 'https://eleven.example/dl/11', 'b1', 'MATCH', {LATER}),
               (2, 'https://twelve.example/dl/12', 'b2', 'MATCH', 0);"
        ),
    );
    posted(
        &directory.0,
        "live",
        &json!([
            outcome("A1", "One", "INJECTED", None),
            outcome("a2", "Two", "SAVED", None),
            outcome(
                "a3",
                "Three",
                "FAILURE",
                Some("/data/downloads/complete/Film.2024")
            ),
            outcome("a4", "Four", "FAILURE", None),
            outcome("a5", "Five", "FAILURE", Some("/elsewhere/Film.2024")),
            outcome("b1", "Eleven", "ALREADY_EXISTS", None),
        ]),
    );
    kept(&directory.0, PASS).await;
    let crossseed = crossseed(Fake::silent(), &directory.0, &data.0);

    let matched = crossseed.matches().await.ok();

    let one = |tracker: &str, decision: MatchDecision| CrossSeedMatch {
        tracker: tracker.to_owned(),
        decision,
    };
    let mut matched = matched.unwrap_or_default();
    for item in &mut matched {
        item.matches.sort_by(|a, b| a.tracker.cmp(&b.tracker));
    }
    matched.sort_by(|a, b| a.item.cmp(&b.item));
    assert_eq!(
        matched,
        vec![
            MatchedItem {
                item: "Film.2024".to_owned(),
                matches: vec![
                    one(
                        "One",
                        MatchDecision::Added {
                            link: format!("{LINK_DIRECTORY}/One/Film.2024"),
                            kind: CrossSeedLink::Hardlink,
                        }
                    ),
                    one(
                        "Two",
                        MatchDecision::NearMiss {
                            difference:
                                "its files are the item's sizes under other names or folders"
                                    .to_owned()
                        }
                    ),
                ],
            },
            MatchedItem {
                item: "Show.S01".to_owned(),
                matches: vec![
                    one(
                        "nine.example",
                        MatchDecision::Skipped {
                            why: "the block list excludes it".to_owned()
                        }
                    ),
                    one(
                        "not a link",
                        MatchDecision::Skipped {
                            why: "the torrent client seeds it already".to_owned()
                        }
                    ),
                    one(
                        "seven.example",
                        MatchDecision::NearMiss {
                            difference: "its files are laid out apart from the item's".to_owned()
                        }
                    ),
                ],
            },
        ]
    );
}

#[tokio::test]
async fn a_match_the_client_refused_across_two_filesystems_is_refused_with_its_source_and_link() {
    let (directory, written) = Directory::running("matches-refused");
    seeded(
        written.as_ref(),
        &format!(
            "INSERT INTO searchee (id, name) VALUES (1, 'null');
             INSERT INTO decision (searchee_id, guid, info_hash, decision, last_seen) VALUES
               (1, 'https://one.example/dl/1', 'a1', 'MATCH', {LATER});"
        ),
    );
    posted(
        &directory.0,
        "live",
        &json!([{
            "info_hash": "a1",
            "tracker": "One",
            "name": "null",
            "result": "FAILURE",
            "path": "/data/dev/null",
            "searchee": null,
        }]),
    );
    kept(&directory.0, PASS).await;
    let crossseed = crossseed(Fake::silent(), &directory.0, Path::new("/"));

    let matched = crossseed.matches().await.ok().unwrap_or_default();

    assert_eq!(
        matched
            .into_iter()
            .flat_map(|item| item.matches)
            .map(|one| one.decision)
            .collect::<Vec<_>>(),
        vec![MatchDecision::Refused {
            source: "/data/dev/null".to_owned(),
            link: format!("{LINK_DIRECTORY}/One/null"),
        }]
    );
}

fn metainfo(name: &str, files: &[(&str, u64)]) -> Vec<u8> {
    let listed = files
        .iter()
        .fold(String::new(), |mut listed, (path, length)| {
            let _ = write!(listed, "d6:lengthi{length}e4:pathl{}:{path}ee", path.len());
            listed
        });
    format!(
        "d4:infod5:filesl{listed}e4:name{}:{name}12:piece lengthi16384e6:pieces0:ee",
        name.len()
    )
    .into_bytes()
}

#[tokio::test]
async fn a_near_miss_names_each_file_its_torrent_adds_and_a_partial_each_file_the_item_lacks() {
    let (directory, written) = Directory::running("matches-partial");
    let cache = directory.0.join("torrent_cache");
    assert!(std::fs::create_dir_all(&cache).is_ok());
    let cached = |info_hash: &str, metainfo: &[u8]| {
        assert!(
            std::fs::write(cache.join(format!("{info_hash}.cached.torrent")), metainfo).is_ok()
        );
    };
    cached(
        "p1",
        &metainfo("Film.Copy", &[("Film.mkv", 1), ("en.srt", 2)]),
    );
    cached("p3", b"junk");
    cached(
        "q1",
        &metainfo("Film.Cut", &[("Film.mkv", 1), ("Extra.mkv", 9)]),
    );
    cached("q2", &metainfo("Other", &[("Other.mkv", 5)]));
    seeded(
        written.as_ref(),
        &format!(
            "INSERT INTO searchee (id, name) VALUES (1, 'Film.2024');
             INSERT INTO client_searchee (client_host, info_hash, name, files, save_path) VALUES
               ('q', 'cc', 'Film.2024', '[{{\"name\":\"Film.mkv\",\"path\":\"Film.2024/Film.mkv\",\"length\":1}}]', '/data/downloads');
             INSERT INTO decision (searchee_id, guid, info_hash, decision, last_seen) VALUES
               (1, 'https://one.example/dl/1', 'p1', 'MATCH_PARTIAL', {LATER}),
               (1, 'https://two.example/dl/2', NULL, 'MATCH_PARTIAL', {LATER}),
               (1, 'https://three.example/dl/3', 'p3', 'MATCH_PARTIAL', {LATER}),
               (1, 'https://four.example/dl/4', 'p4', 'MATCH_PARTIAL', {LATER}),
               (1, 'https://five.example/dl/5', 'q1', 'PARTIAL_SIZE_MISMATCH', {LATER}),
               (1, 'https://six.example/dl/6', 'q2', 'PARTIAL_SIZE_MISMATCH', {LATER}),
               (1, 'https://seven.example/dl/7', 'q3', 'PARTIAL_SIZE_MISMATCH', {LATER});"
        ),
    );
    posted(
        &directory.0,
        "rehearsal",
        &json!([outcome("p4", "Four", "SAVED", None)]),
    );
    kept(
        &directory.0,
        Started {
            dry_run: true,
            ..PASS
        },
    )
    .await;
    let crossseed = crossseed(Fake::silent(), &directory.0, &directory.0);

    let mut decided: Vec<(String, MatchDecision)> = crossseed
        .matches()
        .await
        .ok()
        .unwrap_or_default()
        .into_iter()
        .flat_map(|item| item.matches)
        .map(|one| (one.tracker, one.decision))
        .collect();
    decided.sort_by(|a, b| a.0.cmp(&b.0));

    let near = |difference: &str| MatchDecision::NearMiss {
        difference: difference.to_owned(),
    };
    let adds = "it adds files the item does not hold";
    assert_eq!(
        decided,
        vec![
            ("Four".to_owned(), near(adds)),
            (
                "five.example".to_owned(),
                MatchDecision::Partial {
                    missing: vec!["Film.Cut/Extra.mkv".to_owned()],
                }
            ),
            (
                "one.example".to_owned(),
                near(&format!("{adds}: Film.Copy/en.srt"))
            ),
            ("three.example".to_owned(), near(adds)),
            ("two.example".to_owned(), near(adds)),
        ]
    );
}

#[tokio::test]
async fn a_dry_run_reports_each_match_it_found_as_one_it_would_add() {
    let (directory, written) = Directory::running("matches-dry");
    seeded(
        written.as_ref(),
        &format!(
            "INSERT INTO searchee (id, name) VALUES (1, 'Film.2024');
             INSERT INTO decision (searchee_id, guid, info_hash, decision, last_seen) VALUES
               (1, 'https://one.example/dl/1', 'a1', 'MATCH', {LATER}),
               (1, 'https://two.example/dl/2', 'a2', 'MATCH', {LATER});"
        ),
    );
    posted(
        &directory.0,
        "rehearsal",
        &json!([outcome("a2", "Two", "FAILURE", None)]),
    );
    kept(
        &directory.0,
        Started {
            dry_run: true,
            ..PASS
        },
    )
    .await;
    let crossseed = crossseed(Fake::silent(), &directory.0, &directory.0);

    let decided: Vec<MatchDecision> = crossseed
        .matches()
        .await
        .ok()
        .unwrap_or_default()
        .into_iter()
        .flat_map(|item| item.matches)
        .map(|one| one.decision)
        .collect();

    assert_eq!(decided, vec![MatchDecision::WouldAdd]);
}

#[tokio::test]
async fn the_matches_of_a_stopped_cross_seed_are_unavailable() {
    let directory = Directory::new("matches-stopped");
    kept(&directory.0, PASS).await;
    let crossseed = crossseed_at(&directory.0);

    assert!(matches!(
        crossseed.matches().await,
        Err(Failure::Unavailable { .. })
    ));
}

#[tokio::test]
async fn each_indexer_is_asked_its_capabilities_with_its_key_and_the_client_is_named_unhanded() {
    let (directory, written) = Directory::running("credentials");
    seeded(
        written.as_ref(),
        "INSERT INTO indexer (url, apikey, active, name) VALUES
           ('http://refusing.example/api', 'r', 1, 'Refusing'),
           ('http://gone.example/api', 'g', 1, 'Gone'),
           ('not an address', 'n', 1, 'Nameless');",
    );
    let fake = Fake::by_path(vec![
        (
            "127.0.0.1:9/api?t=caps&apikey=probe",
            Answer::reply(200, "<caps/>"),
        ),
        (
            "refusing.example/api?t=caps&apikey=r",
            Answer::reply(401, ""),
        ),
        ("gone.example", Answer::unreached("refused")),
    ]);
    let crossseed = crossseed(fake, &directory.0, &directory.0);

    let credentials = crossseed.credentials().await.ok();

    let refused = |why: &str| CredentialTaken::Refused {
        why: why.to_owned(),
    };
    assert_eq!(
        credentials.as_ref().map(|taken| taken.client.clone()),
        Some(refused("no torrent client is handed to it"))
    );
    assert_eq!(
        credentials.map(|taken| taken.indexers),
        Some(vec![
            IndexerCredential {
                name: "http://127.0.0.1:9/api".to_owned(),
                credential: CredentialTaken::Accepted,
            },
            IndexerCredential {
                name: "Refusing".to_owned(),
                credential: refused("it answered 401"),
            },
            IndexerCredential {
                name: "Gone".to_owned(),
                credential: refused("it did not answer"),
            },
            IndexerCredential {
                name: "Nameless".to_owned(),
                credential: refused("its address is not one"),
            },
        ])
    );
    assert!(matches!(
        crossseed_at(Directory::new("credentials-stopped").0.as_path())
            .credentials()
            .await,
        Err(Failure::Unavailable { .. })
    ));
}

#[tokio::test]
async fn the_paths_are_the_link_directory_and_each_directory_the_client_saves_into() {
    let (directory, written) = Directory::running("paths");
    seeded(
        written.as_ref(),
        "INSERT INTO client_searchee (client_host, info_hash, name, files, save_path) VALUES
           ('q', 'cc', 'Film', '[]', '/data/downloads/complete/movies');",
    );
    let crossseed = crossseed(Fake::silent(), &directory.0, &directory.0);

    let paths = crossseed.paths().await.ok();

    assert_eq!(
        paths.map(|paths| (paths.link_directory, paths.sources)),
        Some((
            LINK_DIRECTORY.to_owned(),
            vec!["/data/downloads/complete/movies".to_owned()]
        ))
    );
    assert!(matches!(
        crossseed_at(Directory::new("paths-stopped").0.as_path())
            .paths()
            .await,
        Err(Failure::Unavailable { .. })
    ));
}

#[tokio::test]
async fn the_last_match_added_is_searched_again_and_its_source_and_link_read_from_the_disk() {
    let directory = Directory::new("proved");
    let data = Directory::new("proved-data");
    credential(&directory.0);
    let source = data.0.join("downloads/complete/Film.2024");
    let link = data.0.join("downloads/cross-seed/One/Film.2024");
    assert!(std::fs::create_dir_all(data.0.join("downloads/complete")).is_ok());
    assert!(std::fs::create_dir_all(data.0.join("downloads/cross-seed/One")).is_ok());
    assert!(std::fs::write(&source, b"film").is_ok());
    assert!(std::fs::hard_link(&source, &link).is_ok());
    posted(
        &directory.0,
        "live",
        &json!([outcome(
            "a1",
            "One",
            "INJECTED",
            Some("/data/downloads/complete/Film.2024")
        )]),
    );
    let fake = Fake::always(Answer::reply(204, ""));
    let crossseed = crossseed(fake.clone(), &directory.0, &data.0);

    let proved = crossseed.proved().await.ok().flatten();

    assert!(fake.asked_for("http://cross-seed:2468/api/webhook"));
    assert_eq!(
        fake.requests().first().and_then(|asked| asked.body.clone()),
        Some(r#"{"infoHash":"cc"}"#.to_owned())
    );
    assert_eq!(
        proved
            .as_ref()
            .map(|proved| (proved.item.as_str(), proved.indexer.as_str())),
        Some(("Film.2024", "One"))
    );
    assert_eq!(
        proved.as_ref().map(|proved| proved.source.inode),
        proved.as_ref().map(|proved| proved.link.inode)
    );
    assert_eq!(
        proved.map(|proved| proved.link.path),
        Some(format!("{LINK_DIRECTORY}/One/Film.2024"))
    );
}

#[tokio::test]
async fn nothing_is_proved_before_a_match_is_added_or_where_its_files_are_not_there() {
    let directory = Directory::new("proved-none");
    credential(&directory.0);
    let none = crossseed(Fake::silent(), &directory.0, &directory.0);
    assert_eq!(none.proved().await.ok(), Some(None));

    posted(
        &directory.0,
        "live",
        &json!([outcome("a1", "One", "INJECTED", None)]),
    );
    let pathless = crossseed(Fake::silent(), &directory.0, &directory.0);
    assert_eq!(pathless.proved().await.ok(), Some(None));

    posted(
        &directory.0,
        "live",
        &json!([outcome("a1", "One", "INJECTED", Some("/data/gone"))]),
    );
    let gone = crossseed(
        Fake::always(Answer::reply(204, "")),
        &directory.0,
        &directory.0,
    );
    assert_eq!(gone.proved().await.ok(), Some(None));

    let refused = crossseed(
        Fake::always(Answer::reply(401, "")),
        &directory.0,
        &directory.0,
    );
    assert!(matches!(
        refused.proved().await,
        Err(Failure::Unauthorised { .. })
    ));
}

#[tokio::test]
async fn a_record_that_cannot_be_read_is_refused_by_name() {
    let directory = Directory::new("record-unread");
    let made = rusqlite::Connection::open(directory.0.join(super::record::FILE))
        .and_then(|made| made.execute_batch("CREATE TABLE other (id integer);"));
    assert!(made.is_ok());

    assert!(refusal(crossseed_at(&directory.0).paths().await)
        .starts_with("its record could not be read"));
}
