use lemonfiber_ports::service::{Credential, CrossSeedClient, Protocol, TorznabFeed};
use serde_json::{json, Value};

use super::{client_url, rendered, Given, Wiring};
use crate::crossseed::results::Instance;
use crate::crossseed::testing::Directory;

const WEBHOOK: &str = "http://cross-seed-adapter:8080/lemonfiber/cross-seed/results/live/t";

fn client(protocol: &str, credential: Credential) -> CrossSeedClient {
    CrossSeedClient {
        dry_run: false,
        host: "qbittorrent".to_owned(),
        port: 8080,
        protocol: Protocol(protocol.to_owned()),
        credential,
    }
}

fn a_password() -> String {
    ('d'..='q').collect()
}

/// A password holding each mark an address's user part escapes.
fn a_marked_password() -> String {
    ('d'..='g').chain(':'..='@').collect()
}

fn signed(username: &str, password: String) -> Credential {
    Credential::UserPass {
        username: username.to_owned(),
        password,
    }
}

fn feed(url: &str) -> TorznabFeed {
    TorznabFeed {
        name: "Tracker".to_owned(),
        url: url.to_owned(),
        api_key: "k&y".to_owned(),
    }
}

fn told(given: &Given, instance: Instance, webhook: Option<&str>) -> Value {
    rendered(given, instance, "s3cret", webhook)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

#[test]
fn cross_seed_adds_to_the_client_and_links_while_its_rehearsal_only_reads_it_and_saves() {
    let given = Given {
        client: Some(client(
            "qbittorrent",
            signed("lemon@fiber", a_marked_password()),
        )),
        indexers: Some(vec![feed("http://prowlarr:9696/1/api")]),
    };

    assert_eq!(
        told(&given, Instance::Live, Some(WEBHOOK)),
        json!({
            "matchMode": "partial",
            "linkType": "hardlink",
            "skipRecheck": false,
            "autoResumeMaxDownload": 0,
            "includeNonVideos": true,
            "torrentClients": ["qbittorrent:http://cross-seed:s3cret@cross-seed-adapter:8080/client/live/qbittorrent"],
            "useClientTorrents": true,
            "dataDirs": [],
            "linkDirs": ["/data/downloads/cross-seed"],
            "action": "inject",
            "torznab": ["http://prowlarr:9696/1/api?apikey=k%26y"],
            "notificationWebhookUrls": [WEBHOOK],
        })
    );
    assert_eq!(
        told(&given, Instance::Rehearsal, None),
        json!({
            "matchMode": "partial",
            "linkType": "hardlink",
            "skipRecheck": false,
            "autoResumeMaxDownload": 0,
            "includeNonVideos": true,
            "torrentClients": ["qbittorrent:readonly:http://cross-seed:s3cret@cross-seed-adapter:8080/client/rehearsal/qbittorrent"],
            "useClientTorrents": true,
            "dataDirs": [],
            "linkDirs": [],
            "action": "save",
            "torznab": ["http://prowlarr:9696/1/api?apikey=k%26y"],
        })
    );
}

#[test]
fn transmission_is_reached_at_its_rpc_and_nothing_handed_tells_how_to_match_alone() {
    let given = Given {
        client: Some(client("transmission", signed("lemon", a_password()))),
        indexers: None,
    };

    assert_eq!(
        told(&given, Instance::Live, None).get("torrentClients"),
        Some(&json!([
            "transmission:http://cross-seed:s3cret@cross-seed-adapter:8080/client/live/transmission/rpc"
        ]))
    );
    assert_eq!(
        told(&Given::default(), Instance::Rehearsal, None),
        json!({
            "matchMode": "partial",
            "linkType": "hardlink",
            "skipRecheck": false,
            "autoResumeMaxDownload": 0,
            "includeNonVideos": true,
        })
    );
    assert!(rendered(&Given::default(), Instance::Live, "", None)
        .is_ok_and(|text| text.ends_with(b"}\n")));
}

#[test]
fn a_client_cross_seed_cannot_add_to_or_a_feed_that_is_no_address_is_refused_with_why() {
    let refused = |client: &CrossSeedClient| client_url(client).err();

    assert_eq!(
        refused(&client("deluge", signed("a", a_password()))),
        Some("it adds to qBittorrent or Transmission, not deluge".to_owned())
    );
    assert_eq!(
        refused(&client("qbittorrent", Credential::ApiKey(a_password()))),
        Some("it signs in to the torrent client with a username and password".to_owned())
    );
    let mut unaddressed = client("qbittorrent", signed("a", a_password()));
    unaddressed.host = "no host".to_owned();
    assert_eq!(
        refused(&unaddressed),
        Some("no host:8080 is not an address".to_owned())
    );
    let given = Given {
        client: None,
        indexers: Some(vec![feed("not an address")]),
    };
    assert_eq!(
        rendered(&given, Instance::Live, "", None).err(),
        Some("the feed of Tracker is not an address".to_owned())
    );
    let given = Given {
        client: Some(unaddressed),
        indexers: None,
    };
    assert!(rendered(&given, Instance::Live, "", None).is_err());
}

#[tokio::test]
async fn what_was_handed_is_kept_and_read_again_and_nothing_where_none_was_or_it_is_unreadable() {
    let directory = Directory::new("wiring-kept");
    let wiring = Wiring::in_directory(&directory.0);
    let given = Given {
        client: Some(client("qbittorrent", signed("a", a_password()))),
        indexers: Some(vec![feed("http://prowlarr:9696/1/api")]),
    };

    assert_eq!(wiring.given().await, Given::default());
    assert!(wiring.keep(&given).await.is_ok());
    assert_eq!(wiring.given().await, given);
    assert!(std::fs::write(directory.0.join("given.json"), b"not json").is_ok());
    assert_eq!(wiring.given().await, Given::default());
}
