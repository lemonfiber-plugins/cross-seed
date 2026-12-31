use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request as Asked, StatusCode};
use lemonfiber_fixtures::http::{Answer, Fake};
use lemonfiber_ports::service::{
    Credential, CrossSeedFileTested, TestFileMatch, CROSS_SEED_TEST_FILE,
};
use tower::ServiceExt as _;

use super::{router, Offered, Rehearsal, Testing, OFFERED, OFFERING};
use crate::crossseed::client::faked::{answering, clients, whole, within, Shared};
use crate::crossseed::testing::Directory;
use crate::crossseed::torrent::made;
use crate::crossseed::wiring::{QBITTORRENT, TRANSMISSION};

const CONTENTS: &[u8] = b"a file to test with\n";

/// The test against `client`, the rehearsal answering `answer` and saving in `output`.
async fn testing(
    protocol: &str,
    client: &Shared,
    answer: Answer,
    output: &Directory,
) -> (Testing, Arc<Fake>) {
    let http = Fake::always(answer);
    let testing = Testing {
        http: http.clone(),
        clients: clients(),
        client: answering(protocol, client).await,
        rehearsal: Rehearsal {
            at: "http://cross-seed-rehearsal:2468".to_owned(),
            output: output.0.clone(),
            headers: vec![("X-Api-Key".to_owned(), "a-key".to_owned())],
        },
        offered: Arc::new(Offered::default()),
        contents: CONTENTS.to_vec(),
        directory: "/data/downloads".to_owned(),
    };
    (testing, http)
}

/// Why `tested` did not match, and what it left.
fn unmatched(tested: CrossSeedFileTested) -> (String, Option<String>) {
    match tested.matched {
        TestFileMatch::Matched => ("it matched".to_owned(), tested.left),
        TestFileMatch::Unmatched { why } => (why, tested.left),
    }
}

/// What the route a test offers its torrent at answers.
async fn fetched(offered: &Arc<Offered>) -> StatusCode {
    let asked = Asked::builder().uri(OFFERED).body(Body::empty());
    let Ok(asked) = asked else {
        return StatusCode::IM_A_TEAPOT;
    };
    let Ok(answer) = router(Arc::clone(offered)).oneshot(asked).await;
    answer.status()
}

#[tokio::test(start_paused = true)]
async fn a_second_torrent_of_the_file_is_matched_and_all_that_was_put_in_is_taken_out() {
    for protocol in [QBITTORRENT, TRANSMISSION] {
        let client = Shared::default();
        let film = whole("Film.2024", "ff", "/data/downloads", 7);
        within(&client, |held| held.torrents.push(film.clone()));
        let output = Directory::new("own-file-matched");
        let (_, offered_hash) = made(CROSS_SEED_TEST_FILE, CONTENTS, OFFERING);
        let saved = output
            .0
            .join(format!("[lemonfiber]test[{offered_hash}].torrent"));
        let other = output.0.join("[tracker]Film.2024[ff].torrent");
        assert!(std::fs::write(&saved, "saved").is_ok());
        assert!(std::fs::write(&other, "saved").is_ok());
        let (testing, http) = testing(protocol, &client, Answer::reply(200, ""), &output).await;
        let offered = Arc::clone(&testing.offered);

        let tested = testing.run().await;

        assert_eq!(
            tested,
            CrossSeedFileTested {
                matched: TestFileMatch::Matched,
                left: None
            },
            "{protocol}"
        );
        within(&client, |held| {
            assert_eq!(held.added, [CROSS_SEED_TEST_FILE], "{protocol}");
            assert_eq!(held.torrents, [film], "{protocol}");
        });
        assert!(!saved.exists() && other.exists(), "{protocol}");
        assert_eq!(fetched(&offered).await, StatusCode::NOT_FOUND);
        let asked = http.requests();
        let link = format!("http://cross-seed-adapter:8080{OFFERED}");
        assert!(
            asked.iter().all(
                |one| one.url == "http://cross-seed-rehearsal:2468/api/announce"
                    && one
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains(&format!("\"guid\":\"{link}\""))
                            && body.contains(&format!("\"link\":\"{link}\"")))
            ),
            "{asked:?}"
        );
        assert_eq!(asked.len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn what_is_not_matched_says_why_and_is_taken_out_all_the_same() {
    for (stalls, answer, said) in [
        (false, Answer::reply(204, ""), "did not match it"),
        (false, Answer::reply(401, ""), "rehearsal answered 401"),
        (
            true,
            Answer::reply(200, ""),
            "did not hold it whole within 30 seconds",
        ),
    ] {
        let client = Shared::default();
        within(&client, |held| held.stalls = stalls);
        let output = Directory::new("own-file-unmatched");
        let (testing, _) = testing(QBITTORRENT, &client, answer, &output).await;

        let (why, left) = unmatched(testing.run().await);

        assert!(why.contains(said), "{why}");
        assert_eq!(left, None, "{said}");
        assert!(within(&client, |held| held.torrents.is_empty()), "{said}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_torrent_the_client_keeps_is_said_by_name_and_taken_out_by_the_next_test() {
    let client = Shared::default();
    within(&client, |held| held.keeps = true);
    let output = Directory::new("own-file-kept");
    let (first, _) = testing(QBITTORRENT, &client, Answer::reply(200, ""), &output).await;

    let tested = first.run().await;

    assert_eq!(tested.matched, TestFileMatch::Matched);
    assert_eq!(tested.left.as_deref(), Some(CROSS_SEED_TEST_FILE));
    within(&client, |held| held.keeps = false);
    let (second, _) = testing(QBITTORRENT, &client, Answer::reply(200, ""), &output).await;
    assert_eq!(second.run().await.left, None);
    assert!(within(&client, |held| held.torrents.is_empty()));
}

#[tokio::test(start_paused = true)]
async fn a_client_that_does_not_take_the_torrent_leaves_nothing_behind() {
    let client = Shared::default();
    within(&client, |held| held.refuses = true);
    let output = Directory::new("own-file-refused");
    let (testing, http) = testing(TRANSMISSION, &client, Answer::reply(200, ""), &output).await;

    let (why, left) = unmatched(testing.run().await);

    assert_eq!(why, "the torrent client refused torrent-add");
    assert_eq!(left, None);
    assert!(http.requests().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_client_that_is_not_there_or_takes_no_call_is_said_and_nothing_is_asked() {
    for (protocol, said) in [
        (QBITTORRENT, "the torrent client did not answer"),
        (TRANSMISSION, "the torrent client answered 401"),
    ] {
        let output = Directory::new("own-file-unreached");
        let answer = Answer::reply(200, "");
        let (mut testing, http) = testing(protocol, &Shared::default(), answer, &output).await;
        if protocol == QBITTORRENT {
            testing.client.port = 1;
        }
        testing.client.credential = Credential::UserPass {
            username: "somebody".to_owned(),
            password: "else".to_owned(),
        };

        assert_eq!(unmatched(testing.run().await), (said.to_owned(), None));
        assert!(http.requests().is_empty(), "{protocol}");
    }
}

#[tokio::test]
async fn a_torrent_is_fetched_only_while_it_is_offered() {
    let offered = Arc::new(Offered::default());
    assert_eq!(fetched(&offered).await, StatusCode::NOT_FOUND);
    offered.offer(Some(b"a torrent".to_vec()));
    assert_eq!(fetched(&offered).await, StatusCode::OK);
}
