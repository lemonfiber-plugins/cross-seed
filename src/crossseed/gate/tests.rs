use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lemonfiber_ports::service::{Credential, CrossSeedClient};
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::{reached_at, router, secrets, Gate, DOUBLED};
use crate::crossseed::client::faked::{answering, clients, seeds, within, Shared};
use crate::crossseed::results::{Instance, Results};
use crate::crossseed::testing::{a_torrent, seeded, Directory};
use crate::crossseed::torrent::described;
use crate::crossseed::wiring::{Given, Wiring};

/// The tracker the client's torrent is on.
const ONE: &str = "https://one.example/announce/x";

/// Another tracker.
const TWO: &str = "udp://two.example:6969/announce";

/// The sizes of a film and the text beside it.
const FILM: [u64; 2] = [5_000_000, 900];

/// What a test reaches the client through.
struct Way {
    directory: Directory,
    gate: Arc<Gate>,
    results: Arc<Results>,
    client: Shared,
}

/// The way through to a client of `protocol` that seeds a film on [`ONE`].
async fn way(name: &str, protocol: &str) -> Way {
    let (directory, written) = Directory::running(name);
    seeded(
        written.as_ref(),
        r#"UPDATE indexer SET trackers = '["one.example","mirror.example"]'
           WHERE id = (SELECT min(id) FROM indexer)"#,
    );
    let client = Shared::default();
    seeds(&client, "aa", ONE, &FILM);
    let given = Given {
        client: Some(answering(protocol, &client).await),
        indexers: None,
    };
    assert!(Wiring::in_directory(&directory.0)
        .keep(&given)
        .await
        .is_ok());
    assert!(secrets::made(&directory.0).await.is_ok());
    let results = Arc::new(Results::kept_in(&directory.0));
    let gate = Gate::new(clients(), &directory.0, &directory.0, Arc::clone(&results));
    Way {
        directory,
        gate: Arc::new(gate),
        results,
        client,
    }
}

impl Way {
    fn secret(&self, instance: Instance) -> String {
        secrets::of(&self.directory.0, instance).unwrap_or_default()
    }

    /// What `request` is answered: its status and its body.
    async fn asked(&self, request: Request<Body>) -> (StatusCode, String) {
        let Ok(answer) = router(Arc::clone(&self.gate)).oneshot(request).await;
        let status = answer.status();
        let body = to_bytes(answer.into_body(), usize::MAX).await;
        let body = body.unwrap_or_default().to_vec();
        (status, String::from_utf8(body).unwrap_or_default())
    }

    /// What qBittorrent's `call` is answered for `instance`, given `body` of `kind`.
    async fn called(
        &self,
        instance: Instance,
        call: &str,
        (kind, body): (&str, Vec<u8>),
    ) -> (StatusCode, String) {
        let cookie = format!("other=1; SID={}", self.secret(instance));
        self.asked(posted(
            &format!("/client/{}/qbittorrent/api/v2/{call}", instance.segment()),
            &[
                (header::COOKIE, cookie),
                (header::CONTENT_TYPE, kind.to_owned()),
            ],
            body,
        ))
        .await
    }

    /// What adding `metainfo` to qBittorrent is answered, with one more field `beside`.
    async fn adds(&self, metainfo: &[u8], beside: &str) -> (StatusCode, String) {
        let form = form(metainfo, beside);
        self.called(Instance::Live, "torrents/add", form).await
    }

    /// What Transmission's `method` given `arguments` is answered for `instance`.
    async fn told(&self, instance: Instance, method: &str, arguments: &Value) -> Value {
        let pair = STANDARD.encode(format!("cross-seed:{}", self.secret(instance)));
        let body = json!({ "method": method, "arguments": arguments });
        let (status, said) = self
            .asked(posted(
                &format!("/client/{}/transmission/rpc", instance.segment()),
                &[(header::AUTHORIZATION, format!("Basic {pair}"))],
                body.to_string().into_bytes(),
            ))
            .await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_str(&said).unwrap_or_default()
    }

    /// The name of each torrent the client took.
    fn took(&self) -> usize {
        within(&self.client, |held| held.added.len())
    }

    /// How often the client was asked `call`.
    fn times(&self, call: &str) -> usize {
        within(&self.client, |held| {
            held.calls.iter().filter(|one| *one == call).count()
        })
    }
}

fn posted(at: &str, headers: &[(header::HeaderName, String)], body: Vec<u8>) -> Request<Body> {
    let mut request = Request::post(at);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    request.body(Body::from(body)).unwrap_or_default()
}

/// The form cross-seed adds `metainfo` with, holding one more field `beside` where it is named.
fn form(metainfo: &[u8], beside: &str) -> (&'static str, Vec<u8>) {
    let mut form = b"--b\r\nContent-Disposition: form-data; name=\"torrents\"; \
        filename=\"one.torrent\"\r\nContent-Type: application/x-bittorrent\r\n\r\n"
        .to_vec();
    form.extend(metainfo);
    for name in ["savepath", "tags", beside, "foo"] {
        if !name.is_empty() {
            form.extend(
                format!(
                    "\r\n--b\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n/data/links"
                )
                .into_bytes(),
            );
        }
    }
    form.extend(b"\r\n--b--\r\n");
    ("multipart/form-data; boundary=b", form)
}

/// The info hash of a torrent the client holds.
const HASH: &str = "00112233445566778899aabbccddeeff00112233";

/// The form naming the torrents `hashes`.
fn naming(hashes: &str) -> (&'static str, Vec<u8>) {
    let form = format!("hashes={hashes}");
    ("application/x-www-form-urlencoded", form.into_bytes())
}

/// No body, of no kind.
fn nothing() -> (&'static str, Vec<u8>) {
    ("text/plain", Vec::new())
}

#[tokio::test]
async fn data_already_seeding_on_a_tracker_is_not_added_there_again_and_is_on_another() {
    for (name, metainfo) in [
        ("gate-same-tracker", a_torrent("again", &FILM, &[ONE])),
        (
            "gate-mirror",
            a_torrent("again", &FILM, &["http://mirror.example/a"]),
        ),
        (
            "gate-other-text",
            a_torrent("again", &[5_000_000, 40, 7], &[TWO, ONE]),
        ),
    ] {
        for lists in [true, false] {
            let way = way(name, "qbittorrent").await;
            within(&way.client, |held| held.lists = lists);
            let refused = way.adds(&metainfo, "").await;
            assert_eq!(
                refused,
                (StatusCode::CONFLICT, DOUBLED.to_owned()),
                "{name}"
            );
            assert_eq!(way.took(), 0, "{name}");
            let named = described(&metainfo).map(|one| one.info_hash);
            assert!(way.results.is_doubled(&named.unwrap_or_default()), "{name}");
        }
    }
    let way = way("gate-other-tracker", "qbittorrent").await;
    let same_extras = a_torrent("other film, same extras", &[4_100_000, 900], &[ONE]);
    assert_eq!(way.adds(&same_extras, "").await.0, StatusCode::OK);
    let elsewhere = a_torrent("elsewhere", &FILM, &[TWO]);
    assert_eq!(way.adds(&elsewhere, "seedMode").await.0, StatusCode::OK);
    let other_film = a_torrent("other", &[4_000_000], &[ONE]);
    assert_eq!(way.adds(&other_film, "").await.0, StatusCode::OK);
    let untracked = a_torrent("untracked", &FILM, &[]);
    assert_eq!(way.adds(&untracked, "").await.0, StatusCode::OK);
    assert_eq!(way.took(), 4);
}

/// The data of an episode seeds with its season; that of a season does not with one episode.
#[tokio::test]
async fn an_episode_is_the_data_of_its_season_and_a_season_not_that_of_an_episode() {
    let season = [1_000_000, 1_100_000, 1_200_000];
    let way = way("gate-season", "qbittorrent").await;
    seeds(&way.client, "bb", ONE, &season);
    seeds(&way.client, "cc", TWO, &season[..1]);
    let episode = a_torrent("episode", &season[1..2], &[ONE]);
    assert_eq!(way.adds(&episode, "").await.0, StatusCode::CONFLICT);
    let whole = a_torrent("season", &season, &[TWO]);
    assert_eq!(way.adds(&whole, "").await.0, StatusCode::OK);
}

/// Two of the same data found at once: the first is added, and is counted before the client
/// lists it, which is asked for what it holds once.
#[tokio::test]
async fn of_two_found_at_once_on_one_tracker_the_second_is_refused() {
    let way = way("gate-at-once", "qbittorrent").await;
    let first = a_torrent("first", &[8_000_000], &[TWO]);
    let second = a_torrent("second", &[8_000_000], &[TWO]);
    let (one, other) = tokio::join!(way.adds(&first, ""), way.adds(&second, ""));
    let mut answered = [one.0, other.0];
    answered.sort();
    assert_eq!(answered, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!((way.took(), way.times("info")), (1, 1));
}

#[tokio::test]
async fn a_torrent_that_is_not_whole_seeds_nothing_unless_cross_seed_added_it() {
    for (tag, taken) in [("", 1), ("cross-seed", 0)] {
        for protocol in ["qbittorrent", "transmission"] {
            let way = way("gate-part", protocol).await;
            within(&way.client, |held| {
                held.torrents
                    .iter_mut()
                    .for_each(|one| one.complete = false);
                held.about
                    .values_mut()
                    .for_each(|one| one.tag = tag.to_owned());
            });
            let again = a_torrent("again", &FILM, &[ONE]);
            if protocol == "qbittorrent" {
                let _ = way.adds(&again, "").await;
            } else {
                let given = json!({ "metainfo": STANDARD.encode(&again) });
                let _ = way.told(Instance::Live, "torrent-add", &given).await;
            }
            assert_eq!(way.took(), taken, "{protocol} {tag}");
        }
    }
}

#[tokio::test]
async fn nothing_is_added_where_the_client_does_not_answer_or_what_is_added_is_no_torrent() {
    let way = way("gate-in-doubt", "qbittorrent").await;
    let film = a_torrent("again", &FILM, &[TWO]);
    for (metainfo, beside, why) in [
        (b"no torrent".as_slice(), "", "it is not a torrent"),
        (film.as_slice(), "urls", "it adds with urls"),
        (film.as_slice(), "torrents", "it adds with torrents"),
    ] {
        let (status, said) = way.adds(metainfo, beside).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(said.contains(why), "{said}");
    }
    let empty = ("multipart/form-data; boundary=b", b"--b--\r\n".to_vec());
    for form in [empty, nothing()] {
        let answered = way.called(Instance::Live, "torrents/add", form).await;
        assert_eq!(answered.0, StatusCode::CONFLICT);
    }
    let wiring = Wiring::in_directory(&way.directory.0);
    let mut given = wiring.given().await;
    given.client.iter_mut().for_each(|client| client.port = 1);
    assert!(wiring.keep(&given).await.is_ok());
    assert_eq!(way.adds(&film, "").await.0, StatusCode::CONFLICT);
    let read = way.called(Instance::Live, "app/version", nothing()).await;
    assert_eq!(read.0, StatusCode::BAD_GATEWAY);
    assert!(wiring.keep(&Given::default()).await.is_ok());
    assert_eq!(way.adds(&film, "").await.0, StatusCode::CONFLICT);
    let _ = std::fs::remove_file(way.directory.0.join("cross-seed.db"));
    let (status, said) = way.adds(&film, "").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(said.contains("record of its trackers"), "{said}");
    assert_eq!(way.took(), 0);
}

#[tokio::test]
async fn only_what_cross_seed_calls_gets_through_and_only_with_its_own_secret() {
    let way = way("gate-door", "qbittorrent").await;
    let live = way.secret(Instance::Live);
    assert_ne!(live, way.secret(Instance::Rehearsal));
    assert_eq!(live.len(), 64);
    let login = |form: String| {
        posted(
            "/client/live/qbittorrent/api/v2/auth/login",
            &[],
            form.into_bytes(),
        )
    };
    let taken = way
        .asked(login(format!("username=cross-seed&password={live}")))
        .await;
    assert_eq!(taken, (StatusCode::OK, "Ok.".to_owned()));
    let other = way.secret(Instance::Rehearsal);
    for form in [
        format!("username=cross-seed&password={other}"),
        format!("username=admin&password={live}"),
        String::new(),
    ] {
        assert_eq!(way.asked(login(form)).await.0, StatusCode::UNAUTHORIZED);
    }
    let unread = Request::post("/client/live/qbittorrent/api/v2/auth/login")
        .body(Body::from(vec![0xff]))
        .unwrap_or_default();
    assert_eq!(way.asked(unread).await.0, StatusCode::BAD_REQUEST);
    for (at, status) in [
        (
            "/client/live/qbittorrent/api/v2/app/version",
            StatusCode::FORBIDDEN,
        ),
        (
            "/client/other/qbittorrent/api/v2/app/version",
            StatusCode::NOT_FOUND,
        ),
        ("/client/live/transmission/rpc", StatusCode::UNAUTHORIZED),
        ("/client/other/transmission/rpc", StatusCode::NOT_FOUND),
    ] {
        let request = posted(at, &[], Vec::new());
        assert_eq!(way.asked(request).await.0, status, "{at}");
    }
    for call in [
        "torrents/delete",
        "app/setPreferences",
        "torrents/setLocation",
    ] {
        let answered = way.called(Instance::Live, call, nothing()).await;
        assert_eq!(answered.0, StatusCode::NOT_FOUND, "{call}");
    }
    for many in [
        "all",
        "",
        &format!("{HASH}|{HASH}"),
        &format!("{HASH}&deleteFiles=true"),
    ] {
        let answered = way
            .called(Instance::Live, "torrents/stop", naming(many))
            .await;
        assert_eq!(answered.0, StatusCode::BAD_REQUEST, "{many}");
    }
    let endless = ("text/plain", vec![0; super::LARGEST + 1]);
    let answered = way.called(Instance::Live, "torrents/files", endless).await;
    assert_eq!(answered.0, StatusCode::BAD_REQUEST);
    let film = form(&a_torrent("one", &FILM, &[TWO]), "");
    for (call, body, status) in [
        ("torrents/add", film, StatusCode::NOT_FOUND),
        ("torrents/recheck", naming(HASH), StatusCode::NOT_FOUND),
        ("torrents/createTags", nothing(), StatusCode::OK),
    ] {
        let answered = way.called(Instance::Rehearsal, call, body).await;
        assert_eq!(answered.0, status, "{call}");
    }
    assert_eq!((way.took(), way.times("called")), (0, 0));
}

/// A session the client let go of is opened anew, whatever was asked in it.
#[tokio::test]
async fn a_session_the_client_let_go_of_is_opened_again() {
    let way = way("gate-session", "qbittorrent").await;
    let forget = || within(&way.client, |held| held.forgets = 1);
    forget();
    let read = way.called(Instance::Live, "app/version", nothing()).await;
    assert_eq!(read, (StatusCode::OK, "v5.3.1".to_owned()));
    let checked = way
        .called(Instance::Live, "torrents/recheck", naming(HASH))
        .await;
    assert_eq!(checked.0, StatusCode::OK);
    forget();
    let one = a_torrent("one", &[6_000_000], &[TWO]);
    assert_eq!(way.adds(&one, "").await.0, StatusCode::OK);
    forget();
    let two = a_torrent("two", &[7_000_000], &[TWO]);
    assert_eq!(way.adds(&two, "").await.0, StatusCode::OK);
    within(&way.client, |held| held.refuses = true);
    let three = a_torrent("three", &[9_000_000], &[TWO]);
    assert_eq!(way.adds(&three, "").await.0, StatusCode::CONFLICT);
    assert_eq!(way.took(), 2);
}

#[tokio::test]
async fn transmission_is_held_to_the_same() {
    let way = way("gate-rpc", "transmission").await;
    let given = |metainfo: &[u8]| json!({ "metainfo": STANDARD.encode(metainfo), "paused": true });
    let result = |said: &Value| {
        said.get("result")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let success = Some("success".to_owned());
    let again = given(&a_torrent("again", &FILM, &[ONE]));
    let refused = way.told(Instance::Live, "torrent-add", &again).await;
    assert_eq!(result(&refused), Some(DOUBLED.to_owned()));
    let elsewhere = given(&a_torrent("elsewhere", &FILM, &[TWO]));
    let added = way.told(Instance::Live, "torrent-add", &elsewhere).await;
    assert_eq!((result(&added), way.took()), (success.clone(), 1));

    let session = way.told(Instance::Live, "session-get", &json!({})).await;
    assert_eq!(session, json!({ "result": "success", "arguments": {} }));
    for (instance, method, arguments, passes) in [
        (
            Instance::Rehearsal,
            "torrent-get",
            json!({ "fields": ["name"] }),
            true,
        ),
        (
            Instance::Live,
            "torrent-verify",
            json!({ "ids": [HASH] }),
            true,
        ),
        (
            Instance::Rehearsal,
            "torrent-verify",
            json!({ "ids": [HASH] }),
            false,
        ),
        (Instance::Live, "torrent-stop", json!({}), false),
        (
            Instance::Live,
            "torrent-stop",
            json!({ "ids": "recently-active" }),
            false,
        ),
        (
            Instance::Live,
            "torrent-stop",
            json!({ "ids": [HASH, HASH] }),
            false,
        ),
        (
            Instance::Live,
            "torrent-stop",
            json!({ "ids": [HASH], "all": true }),
            false,
        ),
        (Instance::Rehearsal, "torrent-add", elsewhere, false),
        (
            Instance::Live,
            "torrent-remove",
            json!({ "ids": [HASH] }),
            false,
        ),
        (
            Instance::Live,
            "torrent-add",
            json!({ "filename": "http://else.example" }),
            false,
        ),
    ] {
        let said = way.told(instance, method, &arguments).await;
        assert_eq!(result(&said) == success, passes, "{method}: {said}");
    }
    assert_eq!(way.took(), 1);
}

/// Another client handed is signed in to anew: a wrong password passes nothing on, however well
/// the one before was taken, and is presented once.
#[tokio::test]
async fn nothing_of_one_client_is_told_of_another_or_of_another_account() {
    let way = way("gate-another", "qbittorrent").await;
    let again = a_torrent("again", &FILM, &[ONE]);
    assert_eq!(way.adds(&again, "").await.0, StatusCode::CONFLICT);
    let wiring = Wiring::in_directory(&way.directory.0);
    let first = wiring.given().await;
    let wrong = Given {
        client: first.client.clone().map(|client| CrossSeedClient {
            credential: Credential::UserPass {
                username: "operator".to_owned(),
                password: "another".to_owned(),
            },
            ..client
        }),
        indexers: None,
    };
    assert!(wiring.keep(&wrong).await.is_ok());
    for _ in 0..6 {
        let answered = way.called(Instance::Live, "app/version", nothing()).await;
        assert_eq!(answered.0, StatusCode::BAD_GATEWAY);
        assert_eq!(way.adds(&again, "").await.0, StatusCode::CONFLICT);
    }
    assert_eq!((way.times("login"), way.took()), (2, 0));

    let another = Shared::default();
    let given = Given {
        client: Some(answering("qbittorrent", &another).await),
        indexers: None,
    };
    assert!(wiring.keep(&given).await.is_ok());
    assert_eq!(way.adds(&again, "").await.0, StatusCode::OK);
    assert_eq!(within(&another, |held| held.added.len()), 1);
}

/// Of what cross-seed kept, the one file of a torrent refused as doubled goes, and nothing
/// else; and one taken later is kept as any other.
#[tokio::test]
async fn the_file_kept_of_a_doubled_torrent_goes_and_no_other() {
    let way = way("gate-kept", "qbittorrent").await;
    way.gate.let_go().await;
    let output = way.directory.0.join("output");
    let film = a_torrent("again", &FILM, &[ONE]);
    let other = a_torrent("other", &[1], &[ONE]);
    assert!(std::fs::create_dir_all(output.join("folder.torrent")).is_ok());
    for (name, held) in [
        ("doubled.torrent", &film),
        ("other.torrent", &other),
        ("doubled.txt", &film),
        ("broken.torrent", &b"broken".to_vec()),
    ] {
        assert!(std::fs::write(output.join(name), held).is_ok());
    }
    assert_eq!(way.adds(&film, "").await.0, StatusCode::CONFLICT);
    way.gate.let_go().await;
    let mut left: Vec<String> = std::fs::read_dir(&output)
        .into_iter()
        .flatten()
        .filter_map(|one| one.ok()?.file_name().into_string().ok())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "broken.torrent",
            "doubled.txt",
            "folder.torrent",
            "other.torrent"
        ]
    );

    within(&way.client, |held| held.torrents.clear());
    let again = Gate::new(
        clients(),
        &way.directory.0,
        &way.directory.0,
        Arc::clone(&way.results),
    );
    let hash = described(&film)
        .map(|one| one.info_hash)
        .unwrap_or_default();
    assert!(Results::kept_in(&way.directory.0).is_doubled(&hash));
    let later = Way {
        gate: Arc::new(again),
        ..way
    };
    assert_eq!(later.adds(&film, "").await.0, StatusCode::OK);
    assert!(!later.results.is_doubled(&hash));
}

#[test]
fn each_cross_seed_reaches_the_client_through_the_adapter() {
    assert_eq!(
        reached_at("transmission", Instance::Rehearsal, "s"),
        "http://cross-seed:s@cross-seed-adapter:8080/client/rehearsal/transmission/rpc"
    );
}
