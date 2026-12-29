use lemonfiber_ports::service::{
    CrossSeedFileTested, CrossSeedTestFile, CrossSeedTested, TestFileMatch, CROSS_SEED_TEST_FILE,
};

use super::*;
use crate::crossseed::client::faked::{answering, whole, within, Shared};
use crate::crossseed::client::Torrent;
use crate::crossseed::wiring::{Given, Wiring, QBITTORRENT};

/// Where the core writes the file it tests with.
const FILE: &str = "/data/downloads/lemonfiber-cross-seed-test.txt";

/// cross-seed in `directory`, the data root there too, handed a client holding `held`.
async fn handed(http: Arc<Fake>, directory: &Directory, held: Vec<Torrent>) -> CrossSeed {
    credential(&directory.0);
    let client = Shared::default();
    within(&client, |holding| holding.torrents = held);
    let given = Given {
        client: Some(answering(QBITTORRENT, &client).await),
        indexers: None,
    };
    assert!(Wiring::in_directory(&directory.0)
        .keep(&given)
        .await
        .is_ok());
    crossseed(http, &directory.0, &directory.0)
}

/// Record the client's torrent `name`, whose info hash is `hash`, as cross-seed reads it, and
/// what `statements` say of it.
fn recorded(written: Option<&rusqlite::Connection>, name: &str, hash: &str, statements: &str) {
    seeded(
        written,
        &format!(
            "INSERT INTO client_searchee (client_host, info_hash, name, title, files, save_path)
             VALUES ('client', '{hash}', '{name}', '{name}', '[]', '/data/downloads');
             INSERT INTO searchee (name) VALUES ('{name}');
             {statements}"
        ),
    );
}

/// A film the client holds.
fn film() -> Torrent {
    whole("Film.2024", "ff", "/data/downloads/films", 9)
}

#[tokio::test(start_paused = true)]
async fn an_item_the_client_holds_answered_by_an_indexer_is_matched_whether_held_or_not() {
    for decision in ["SAME_INFO_HASH", "INFO_HASH_ALREADY_EXISTS", "MATCH"] {
        let (directory, written) = Directory::running("test-match");
        recorded(
            written.as_ref(),
            "Film.2024",
            "ff",
            &format!(
                "INSERT INTO decision (searchee_id, guid, decision, last_seen)
                 SELECT id, 'https://tracker.example/1', '{decision}', {LATER}
                 FROM searchee WHERE name = 'Film.2024';"
            ),
        );
        let fake = Fake::always(Answer::reply(204, ""));
        let crossseed = handed(fake.clone(), &directory, vec![film()]).await;

        let tested = crossseed.test_match(0).await;

        assert_eq!(
            tested.ok(),
            Some(CrossSeedTested::Matched {
                item: "Film.2024".to_owned(),
                indexer: "tracker.example".to_owned(),
                directory: "/data/downloads/films".to_owned(),
            }),
            "{decision}"
        );
        assert!(fake.asked_for("http://cross-seed-rehearsal:2468/api/webhook"));
        assert!(!fake.asked_for("http://cross-seed:2468/"));
        assert!(fake.requests().iter().any(|asked| asked
            .body
            .as_deref()
            .is_some_and(|body| body.contains(r#""infoHash":"ff""#)
                && body.contains(r#""ignoreExcludeRecentSearch":true"#))));
    }
}

#[tokio::test(start_paused = true)]
async fn one_item_is_searched_for_at_each_turn_the_largest_first_and_round_again() {
    let (directory, written) = Directory::running("test-unmatched");
    recorded(
        written.as_ref(),
        "Film.2024",
        "ff",
        &format!(
            "INSERT INTO decision (searchee_id, guid, decision, last_seen)
             SELECT id, 'https://tracker.example/1', 'SIZE_MISMATCH', {LATER}
             FROM searchee WHERE name = 'Film.2024';
             INSERT INTO decision (searchee_id, guid, decision, last_seen)
             SELECT id, 'https://tracker.example/2', 'MATCH', 1
             FROM searchee WHERE name = 'Film.2024';
             INSERT INTO timestamp (searchee_id, indexer_id, last_searched)
             SELECT id, 1, {LATER} FROM searchee WHERE name = 'Film.2024';"
        ),
    );
    let held = vec![
        whole("small", "aa", "/data/downloads", 1),
        whole("medium", "bb", "/data/downloads", 5),
        film(),
        whole("large", "cc", "/data/downloads", 20),
    ];
    let fake = Fake::always(Answer::reply(204, ""));
    let crossseed = handed(fake.clone(), &directory, held).await;

    for (turn, item) in [
        (0, "large"),
        (1, "Film.2024"),
        (2, "medium"),
        (3, "small"),
        (4, "large"),
    ] {
        let before = fake.requests().len();
        assert_eq!(
            crossseed.test_match(turn).await.ok(),
            Some(CrossSeedTested::Unmatched {
                item: item.to_owned()
            })
        );
        let searches = fake
            .requests()
            .iter()
            .skip(before)
            .filter(|asked| asked.url.ends_with("/api/webhook"))
            .count();
        assert_eq!(searches, 1, "{item}");
    }
}

#[tokio::test]
async fn a_client_holding_only_what_is_not_searched_for_holds_nothing_to_test_with() {
    let directory = Directory::new("test-nothing");
    let unfinished = Torrent {
        complete: false,
        ..film()
    };
    let held = vec![
        unfinished,
        whole("Film.2024", "aa", "/data/downloads/cross-seed/One", 9),
        whole(CROSS_SEED_TEST_FILE, "bb", "/data/downloads", 9),
    ];
    let holding = handed(Fake::silent(), &directory, held).await;
    let unhanded_in = Directory::new("test-unhanded");
    let unhanded = crossseed(Fake::silent(), &unhanded_in.0, &unhanded_in.0);

    for one in [holding, unhanded] {
        assert_eq!(
            one.test_match(0).await.ok(),
            Some(CrossSeedTested::NothingHeld)
        );
    }
}

/// Why no indexer was searched, or what became of it instead.
fn unsearched(tested: Result<CrossSeedTested, Failure>) -> String {
    match tested {
        Ok(CrossSeedTested::Unsearched { why }) => why,
        other => format!("not unsearched: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_test_that_ends_before_the_indexers_are_searched_says_none_was() {
    let directory = Directory::new("test-unsearched");
    let silent = handed(Fake::silent(), &directory, vec![film()]).await;
    assert!(unsearched(silent.test_match(0).await).contains("cross-seed"));

    let refusing = Fake::by_path(vec![
        ("/api/ping", Answer::reply(200, "OK")),
        ("/api/webhook", Answer::reply(500, "it is stopping")),
    ]);
    let refused = handed(refusing, &directory, vec![film()]).await;
    assert!(unsearched(refused.test_match(0).await).contains("it is stopping"));

    let clientless = Given {
        client: Some(lemonfiber_ports::service::CrossSeedClient {
            port: 1,
            ..answering(QBITTORRENT, &Shared::default()).await
        }),
        indexers: None,
    };
    assert!(Wiring::in_directory(&directory.0)
        .keep(&clientless)
        .await
        .is_ok());
    assert_eq!(
        unsearched(refused.test_match(0).await),
        "the torrent client did not answer"
    );

    let keyless = handed(
        Fake::always(Answer::reply(204, "")),
        &directory,
        vec![film()],
    )
    .await;
    assert!(std::fs::remove_file(directory.0.join("upstream.json")).is_ok());
    assert!(!unsearched(keyless.test_match(0).await).starts_with("not"));
}

#[tokio::test(start_paused = true)]
async fn a_search_whose_record_cannot_be_read_is_not_said_to_be_none() {
    let directory = Directory::new("test-unread");
    let http = Fake::always(Answer::reply(204, ""));
    let crossseed = handed(http.clone(), &directory, vec![film()]).await;

    assert!(crossseed.test_match(0).await.is_err());
    assert!(http.asked_for("/api/webhook"));
}

#[tokio::test(start_paused = true)]
async fn the_cores_own_file_is_tested_and_any_other_is_refused() {
    let directory = Directory::new("test-file");
    assert!(std::fs::create_dir_all(directory.0.join("downloads")).is_ok());
    let crossseed = handed(Fake::always(Answer::reply(200, "")), &directory, Vec::new()).await;
    let asked = |path: &str| CrossSeedTestFile {
        path: path.to_owned(),
    };
    let why = |tested: Result<CrossSeedFileTested, Failure>| match tested.map(|one| one.matched) {
        Ok(TestFileMatch::Unmatched { why }) => why,
        other => format!("{other:?}"),
    };

    assert_eq!(
        why(crossseed.test_file(&asked(FILE)).await),
        "the file to test with is not there to read"
    );
    assert!(std::fs::write(
        directory.0.join("downloads").join(CROSS_SEED_TEST_FILE),
        "a file"
    )
    .is_ok());
    assert_eq!(
        crossseed.test_file(&asked(FILE)).await.ok(),
        Some(CrossSeedFileTested {
            matched: TestFileMatch::Matched,
            left: None
        })
    );
    for other in [
        "/data/downloads/Film.2024",
        "/etc/lemonfiber-cross-seed-test.txt",
        "/data/../etc/lemonfiber-cross-seed-test.txt",
    ] {
        assert_eq!(
            why(crossseed.test_file(&asked(other)).await),
            "it is not the file lemonfiber tests with",
            "{other}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_file_is_not_put_in_the_client_while_the_rehearsal_does_not_answer() {
    let directory = Directory::new("test-file-silent");
    assert!(std::fs::create_dir_all(directory.0.join("downloads")).is_ok());
    let file = directory.0.join("downloads").join(CROSS_SEED_TEST_FILE);
    assert!(std::fs::write(file, "a file").is_ok());
    let crossseed = handed(Fake::silent(), &directory, Vec::new()).await;

    let tested = crossseed
        .test_file(&CrossSeedTestFile {
            path: FILE.to_owned(),
        })
        .await;

    assert!(tested.is_ok_and(
        |one| one.left.is_none() && matches!(one.matched, TestFileMatch::Unmatched { .. })
    ));
}

#[tokio::test]
async fn a_file_is_not_tested_before_a_client_is_handed() {
    let directory = Directory::new("test-file-unhanded");
    let crossseed = crossseed(Fake::silent(), &directory.0, &directory.0);

    let tested = crossseed
        .test_file(&CrossSeedTestFile {
            path: FILE.to_owned(),
        })
        .await;

    assert!(matches!(
        tested.map(|one| one.matched),
        Ok(TestFileMatch::Unmatched { why }) if why == "no torrent client is handed to it"
    ));
}

#[tokio::test]
async fn a_dry_run_says_nothing_of_the_file_a_test_matched_meanwhile() {
    let (directory, written) = Directory::running("test-unreported");
    recorded(
        written.as_ref(),
        CROSS_SEED_TEST_FILE,
        "ee",
        &format!(
            "INSERT INTO decision (searchee_id, guid, info_hash, decision, last_seen)
             SELECT id, 'http://cross-seed-adapter:8080/t', 'dd', 'MATCH', {LATER}
             FROM searchee WHERE name = '{CROSS_SEED_TEST_FILE}';"
        ),
    );
    kept(
        &directory.0,
        Started {
            dry_run: true,
            ..PASS
        },
    )
    .await;

    let reported = crossseed_at(&directory.0).matches().await;

    assert_eq!(reported.ok(), Some(Vec::new()));
}
