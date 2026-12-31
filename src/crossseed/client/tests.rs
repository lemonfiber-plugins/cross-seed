use lemonfiber_ports::service::{Credential, CrossSeedClient};

use super::faked::{answering, web, whole, within, Shared};
use super::TorrentClient;
use crate::crossseed::torrent::made;
use crate::crossseed::wiring::{QBITTORRENT, TRANSMISSION};

/// What became of asking a client, a failure said.
fn why<T: std::fmt::Debug>(came_to: Result<T, String>) -> String {
    came_to.map_or_else(|why| why, |did| format!("not refused: {did:?}"))
}

#[tokio::test]
async fn a_torrent_is_added_to_either_client_and_taken_out_again_leaving_the_others() {
    let (metainfo, info_hash) = made("a file.txt", b"held", "one");
    for protocol in [QBITTORRENT, TRANSMISSION] {
        let holding = Shared::default();
        let film = whole("Film.2024", "ff", "/data/downloads", 7);
        within(&holding, |held| held.torrents.push(film.clone()));
        let given = answering(protocol, &holding).await;
        let signed_in = TorrentClient::signed_in(web(), &given).await;
        assert!(signed_in.is_ok(), "{protocol}: {:?}", signed_in.err());
        let Ok(mut client) = signed_in else { return };

        let added = client.add(&metainfo, "/data/elsewhere").await;
        let with = client.held().await;
        let removed = client.remove(&info_hash).await;
        let without = client.held().await;

        let ours = whole("a file.txt", &info_hash, "/data/elsewhere", 4);
        assert_eq!(added, Ok(()), "{protocol}");
        assert_eq!(with, Ok(vec![film.clone(), ours]), "{protocol}");
        assert_eq!(removed, Ok(()), "{protocol}");
        assert_eq!(without, Ok(vec![film]), "{protocol}");
    }
}

#[tokio::test]
async fn a_client_that_refuses_or_does_not_answer_says_which() {
    let (metainfo, _) = made("a file.txt", b"held", "one");
    for protocol in [QBITTORRENT, TRANSMISSION] {
        let holding = Shared::default();
        within(&holding, |held| held.refuses = true);
        let given = answering(protocol, &holding).await;
        let Ok(mut client) = TorrentClient::signed_in(web(), &given).await else {
            unreachable!("{protocol} takes its credential")
        };
        let said = why(client.add(&metainfo, "/data").await);
        assert!(
            [
                "the torrent client answered 409",
                "the torrent client refused torrent-add"
            ]
            .contains(&said.as_str()),
            "{protocol}: {said}"
        );

        let unknown = why(client.called("session-close", &serde_json::json!({})).await);
        assert!(unknown.starts_with("the torrent client "), "{unknown}");

        let wrong = CrossSeedClient {
            credential: Credential::UserPass {
                username: "somebody".to_owned(),
                password: "else".to_owned(),
            },
            ..given.clone()
        };
        let said = match TorrentClient::signed_in(web(), &wrong).await {
            Ok(mut client) => why(client.held().await),
            Err(why) => why,
        };
        assert!(
            [
                "the torrent client refused the username and password",
                "the torrent client answered 401",
            ]
            .contains(&said.as_str()),
            "{protocol}: {said}"
        );

        let silent = CrossSeedClient { port: 1, ..given };
        let said = match TorrentClient::signed_in(web(), &silent).await {
            Ok(mut client) => why(client.held().await),
            Err(why) => why,
        };
        assert_eq!(said, "the torrent client did not answer", "{protocol}");
    }
}

#[tokio::test]
async fn a_client_handed_with_a_key_alone_is_not_signed_in_to() {
    let given = CrossSeedClient {
        credential: Credential::ApiKey("a-key".to_owned()),
        ..answering(QBITTORRENT, &Shared::default()).await
    };

    let refused = TorrentClient::signed_in(web(), &given).await;

    assert!(refused.is_err_and(|why| why.contains("a username and password")));
}
