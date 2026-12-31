//! What is handed each cross-seed, and the client handed signed in to.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use lemonfiber_fixtures::http::{Answer, Fake};
use lemonfiber_ports::http::{Http, Method};
use lemonfiber_ports::service::{
    Credential, CredentialTaken, CrossSeedClient, CrossSeedIndexers, CrossSeeding as _, Handed,
    Protocol, TorznabFeed,
};
use serde_json::json;

use super::{credential, read_only, refusal, writable};
use crate::crossseed::gate::{self, secrets};
use crate::crossseed::results::Instance;
use crate::crossseed::testing::{seeded, Directory};
use crate::crossseed::wiring::{digest, FILE, READ};
use crate::crossseed::{CrossSeed, Upstream, LINK_DIRECTORY};

/// cross-seed asked through `http`, its configuration and the adapter's at `directory`,
/// its rehearsal's beside them.
fn wired(http: Arc<dyn Http>, directory: &Path) -> CrossSeed {
    let rehearsal = directory.join("rehearsal");
    assert!(std::fs::create_dir_all(&rehearsal).is_ok());
    CrossSeed::new(
        (http, crate::crossseed::client::faked::web()),
        (
            Upstream {
                at: "http://cross-seed:2468".to_owned(),
                directory: directory.to_path_buf(),
            },
            Upstream {
                at: "http://cross-seed-rehearsal:2468".to_owned(),
                directory: rehearsal,
            },
        ),
        directory,
        directory,
    )
}

fn a_password() -> String {
    ('d'..='q').collect()
}

fn handed_client(protocol: &str, dry_run: bool) -> CrossSeedClient {
    CrossSeedClient {
        dry_run,
        host: "torrent".to_owned(),
        port: 8080,
        protocol: Protocol(protocol.to_owned()),
        credential: Credential::UserPass {
            username: "lemon".to_owned(),
            password: a_password(),
        },
    }
}

fn handed_indexers(url: &str) -> CrossSeedIndexers {
    CrossSeedIndexers {
        dry_run: false,
        indexers: vec![TorznabFeed {
            name: "Tracker".to_owned(),
            url: url.to_owned(),
            api_key: "k".to_owned(),
        }],
    }
}

/// What `directory`'s instance was told, or none where it was told nothing.
fn told(directory: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read(directory.join(FILE)).ok()?;
    serde_json::from_slice(&text).ok()
}

#[tokio::test]
async fn the_client_and_the_indexers_handed_are_told_each_instance_and_hold_once_it_restarts() {
    let directory = Directory::new("handed");
    credential(&directory.0);
    let crossseed = wired(Fake::silent(), &directory.0);
    let rehearsal = directory.0.join("rehearsal");

    assert_eq!(
        crossseed
            .use_client(&handed_client("qbittorrent", false))
            .await
            .ok(),
        Some(Handed::OnRestart)
    );
    assert_eq!(
        crossseed
            .use_client(&handed_client("qbittorrent", false))
            .await
            .ok(),
        Some(Handed::Unchanged)
    );
    assert_eq!(
        crossseed
            .use_indexers(&handed_indexers("http://prowlarr:9696/1/api"))
            .await
            .ok(),
        Some(Handed::OnRestart)
    );

    let reached_at = |instance: Instance| {
        let secret = secrets::of(&directory.0, instance).unwrap_or_default();
        assert!(!secret.is_empty());
        gate::reached_at("qbittorrent", instance, &secret)
    };
    let webhook = |instance: &str| {
        format!("http://cross-seed-adapter:8080/lemonfiber/cross-seed/results/{instance}/t")
    };
    assert_eq!(
        told(&directory.0),
        Some(json!({
            "matchMode": "partial",
            "linkType": "hardlink",
            "skipRecheck": false,
            "autoResumeMaxDownload": 0,
            "includeNonVideos": true,
            "torrentClients": [format!("qbittorrent:{}", reached_at(Instance::Live))],
            "useClientTorrents": true,
            "dataDirs": [],
            "linkDirs": [LINK_DIRECTORY],
            "action": "inject",
            "torznab": ["http://prowlarr:9696/1/api?apikey=k"],
            "notificationWebhookUrls": [webhook("live")],
        }))
    );
    assert_eq!(
        told(&rehearsal).and_then(|told| told.get("notificationWebhookUrls").cloned()),
        Some(json!([webhook("rehearsal")]))
    );
    assert_eq!(
        told(&rehearsal).and_then(|told| told.get("torrentClients").cloned()),
        Some(json!([format!(
            "qbittorrent:readonly:{}",
            reached_at(Instance::Rehearsal)
        )]))
    );
    let mode = std::fs::metadata(directory.0.join(FILE))
        .map(|written| written.permissions().mode() & 0o777);
    assert_eq!(mode.ok(), Some(0o600));
}

#[tokio::test]
async fn a_dry_run_writes_nothing_and_answers_what_handing_would_come_to() {
    let directory = Directory::new("handed-dry");
    credential(&directory.0);
    let crossseed = wired(Fake::silent(), &directory.0);

    assert_eq!(
        crossseed
            .use_client(&handed_client("transmission", true))
            .await
            .ok(),
        Some(Handed::OnRestart)
    );
    assert_eq!(told(&directory.0), None);
    assert_eq!(
        crate::crossseed::wiring::Wiring::in_directory(&directory.0)
            .given()
            .await,
        crate::crossseed::wiring::Given::default()
    );
    crossseed
        .use_client(&handed_client("transmission", false))
        .await
        .ok();
    assert_eq!(
        crossseed
            .use_client(&handed_client("transmission", true))
            .await
            .ok(),
        Some(Handed::Unchanged)
    );
}

#[tokio::test]
async fn what_cross_seed_cannot_take_or_what_cannot_be_written_is_refused_and_nothing_told() {
    let directory = Directory::new("handed-refused");
    credential(&directory.0);
    let crossseed = wired(Fake::silent(), &directory.0);

    assert_eq!(
        refusal(crossseed.use_client(&handed_client("deluge", false)).await),
        "it adds to qBittorrent or Transmission alone"
    );
    assert_eq!(
        refusal(
            crossseed
                .use_indexers(&handed_indexers("not an address"))
                .await
        ),
        "where an indexer's feed is reached is not an address"
    );
    assert_eq!(told(&directory.0), None);
    read_only(&directory.0);
    let unwritten = refusal(
        crossseed
            .use_client(&handed_client("qbittorrent", false))
            .await,
    );
    writable(&directory.0);
    assert_eq!(
        unwritten,
        "what it is handed could not be written: Permission denied"
    );
}

#[tokio::test]
async fn another_client_handed_has_refused_no_torrent_as_doubled() {
    let directory = Directory::new("handed-another");
    credential(&directory.0);
    let kept = directory.0.join("doubled.json");
    assert!(std::fs::write(&kept, r#"["a1"]"#).is_ok());
    let crossseed = wired(Fake::silent(), &directory.0);
    for (port, dry_run, doubled) in [
        (8080, false, true),
        (8080, false, true),
        (8081, true, true),
        (8081, false, false),
        (8082, false, false),
    ] {
        let given = CrossSeedClient {
            port,
            ..handed_client("qbittorrent", dry_run)
        };
        assert!(crossseed.use_client(&given).await.is_ok());
        assert_eq!(crossseed.results().is_doubled("a1"), doubled, "{port}");
    }
    assert_eq!(std::fs::read(&kept).ok().as_deref(), Some(b"[]".as_slice()));
}

/// cross-seed at `directory` started with what it is told now, as its configuration notes it.
fn started(directory: &Path) {
    let read = std::fs::read(directory.join(FILE)).unwrap_or_default();
    assert!(std::fs::write(directory.join(READ), digest(&read)).is_ok());
}

/// A restart that failed is owed until cross-seed has read what it was told; the rehearsal,
/// started again before it, is not what says so.
#[tokio::test]
async fn a_restart_owed_is_answered_until_cross_seed_runs_with_what_it_was_told() {
    let directory = Directory::new("handed-owed");
    credential(&directory.0);
    let crossseed = wired(Fake::silent(), &directory.0);
    let client = handed_client("qbittorrent", false);
    let rehearsed = handed_client("qbittorrent", true);
    started(&directory.0);

    let first = crossseed.use_client(&client).await.ok();
    let rehearsal = crossseed.use_client(&rehearsed).await.ok();
    let again = crossseed.use_client(&client).await.ok();
    assert_eq!([first, rehearsal, again], [Some(Handed::OnRestart); 3]);

    started(&directory.0);
    assert!(std::fs::write(directory.0.join("rehearsal").join(READ), "another").is_ok());
    let held = crossseed.use_client(&client).await.ok();
    assert_eq!(held, Some(Handed::Unchanged));
}

/// The record keeps an indexer handed by address alone; it is answered by the name it was
/// handed under.
#[tokio::test]
async fn an_indexer_handed_is_named_as_it_was_handed() {
    let (directory, written) = Directory::running("handed-named");
    credential(&directory.0);
    seeded(
        written.as_ref(),
        "INSERT INTO indexer (url, apikey, active) VALUES ('http://prowlarr:9696/1/api', 'k', 1);",
    );
    let crossseed = wired(
        Fake::by_path(vec![("prowlarr:9696", Answer::reply(200, "<caps/>"))]),
        &directory.0,
    );
    let handed = crossseed
        .use_indexers(&handed_indexers("http://prowlarr:9696/1/api"))
        .await;
    assert_eq!(handed.ok(), Some(Handed::OnRestart));

    let taken = crossseed.credentials().await.ok();

    let named = taken.and_then(|mut taken| taken.indexers.pop());
    assert_eq!(
        named.map(|one| (one.name, one.credential)),
        Some(("Tracker".to_owned(), CredentialTaken::Accepted))
    );
}

/// The credentials, the torrent client `client` handed, signed in to through `http`.
async fn client_taken(
    name: &str,
    client: CrossSeedClient,
    http: Arc<Fake>,
) -> Option<CredentialTaken> {
    let (directory, _written) = Directory::running(name);
    credential(&directory.0);
    let crossseed = wired(http, &directory.0);
    crossseed.use_client(&client).await.ok()?;
    crossseed.credentials().await.ok().map(|taken| taken.client)
}

#[tokio::test]
async fn a_sign_in_answered_with_no_content_is_accepted() {
    let login = "torrent:8080/api/v2/auth/login";
    let fake = Fake::by_path(vec![(login, Answer::reply(204, ""))]);

    assert_eq!(
        client_taken("signed-in-empty", handed_client("qbittorrent", false), fake).await,
        Some(CredentialTaken::Accepted)
    );
}

#[tokio::test]
async fn the_client_handed_is_signed_in_to_as_cross_seed_signs_in_to_qbittorrent() {
    let refused = |why: &str| {
        Some(CredentialTaken::Refused {
            why: why.to_owned(),
        })
    };
    let login = "torrent:8080/api/v2/auth/login";
    let fake = Fake::by_path(vec![(login, Answer::reply(200, "Ok."))]);
    assert_eq!(
        client_taken(
            "signed-in",
            handed_client("qbittorrent", false),
            Arc::clone(&fake)
        )
        .await,
        Some(CredentialTaken::Accepted)
    );
    let asked = fake
        .requests()
        .into_iter()
        .find(|asked| asked.url.contains(login));
    assert_eq!(
        asked.as_ref().and_then(|asked| asked.body.clone()),
        Some("username=lemon&password=defghijklmnopq".to_owned())
    );
    assert!(asked.is_some_and(|asked| asked.method == Method::Post
        && asked.headers.contains(&(
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned()
        ))));

    for (answer, said) in [
        (
            Answer::reply(200, "Fails."),
            "it refused the username and password",
        ),
        (Answer::reply(403, ""), "it answered 403"),
        (Answer::unreached("refused"), "it did not answer"),
    ] {
        assert_eq!(
            client_taken(
                "signed-out",
                handed_client("qbittorrent", false),
                Fake::by_path(vec![(login, answer)])
            )
            .await,
            refused(said)
        );
    }
}

#[tokio::test]
async fn the_client_handed_is_signed_in_to_as_cross_seed_signs_in_to_transmission() {
    let rpc = "torrent:8080/transmission/rpc";
    let fake = Fake::by_path(vec![(rpc, Answer::reply(409, ""))]);
    assert_eq!(
        client_taken(
            "transmission",
            handed_client("transmission", false),
            Arc::clone(&fake)
        )
        .await,
        Some(CredentialTaken::Accepted)
    );
    assert!(fake.requests().iter().any(|asked| asked.url.contains(rpc)
        && asked.headers.contains(&(
            "Authorization".to_owned(),
            "Basic bGVtb246ZGVmZ2hpamtsbW5vcHE=".to_owned()
        ))));

    for (status, said) in [
        (401, "it refused the username and password"),
        (500, "it answered 500"),
    ] {
        assert_eq!(
            client_taken(
                "transmission-refused",
                handed_client("transmission", false),
                Fake::by_path(vec![(rpc, Answer::reply(status, ""))])
            )
            .await,
            Some(CredentialTaken::Refused {
                why: said.to_owned()
            })
        );
    }
}

#[tokio::test]
async fn a_client_kept_with_a_key_is_one_it_cannot_sign_in_to() {
    let (directory, _written) = Directory::running("signed-key");
    credential(&directory.0);
    let kept = crate::crossseed::wiring::Given {
        client: Some(CrossSeedClient {
            credential: Credential::ApiKey(a_password()),
            ..handed_client("qbittorrent", false)
        }),
        indexers: None,
    };
    assert!(crate::crossseed::wiring::Wiring::in_directory(&directory.0)
        .keep(&kept)
        .await
        .is_ok());

    assert_eq!(
        wired(Fake::silent(), &directory.0)
            .credentials()
            .await
            .ok()
            .map(|taken| taken.client),
        Some(CredentialTaken::Refused {
            why: "it signs in to the torrent client with a username and password".to_owned()
        })
    );
}
