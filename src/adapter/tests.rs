use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use lemonfiber_adapter_kit::testing::unborne;
use lemonfiber_contract::adapter::{about_path, ready_path};
use lemonfiber_fixtures::http::{Answer, Fake};
use lemonfiber_ports::http::Http;
use tower::ServiceExt as _;

use super::{about, kit, router, DIGEST, RELEASE, UPSTREAM};
use crate::crossseed::results::Instance;
use crate::crossseed::testing::Directory;
use crate::crossseed::{CrossSeed, Upstream};

fn a_key() -> String {
    ('e'..='t').collect()
}

fn crossseed(http: Arc<dyn Http>, directory: &Directory) -> Arc<CrossSeed> {
    let upstream = |at: &str| Upstream {
        at: at.to_owned(),
        directory: directory.0.clone(),
    };
    Arc::new(CrossSeed::new(
        (http, crate::crossseed::client::faked::web()),
        (
            upstream("http://cross-seed:2468"),
            upstream("http://cross-seed-rehearsal:2468"),
        ),
        &directory.0,
        &directory.0,
    ))
}

async fn answered(
    crossseed: Arc<CrossSeed>,
    path: &str,
    key: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let mut request = Request::builder().method("GET").uri(path);
    if let Some(key) = key {
        request = request.header(header::AUTHORIZATION, format!("Bearer {key}"));
    }
    let Ok(request) = request.body(Body::empty()) else {
        return (StatusCode::IM_A_TEAPOT, Vec::new());
    };
    let Ok(response) = router(a_key(), crossseed).oneshot(request).await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .map(|bytes| bytes.to_vec())
        .unwrap_or_default();
    (status, body)
}

#[test]
fn it_says_it_speaks_torrent_crossseed_for_the_cross_seed_its_recordings_were_taken_from() {
    let about = about();

    assert_eq!(about.speaks, vec!["torrent.crossseed@1.1".to_owned()]);
    assert_eq!(about.upstream, UPSTREAM);
    assert_eq!(
        about
            .releases
            .first()
            .map(|one| (one.version.as_str(), one.digest.as_str())),
        Some((RELEASE, DIGEST))
    );
}

#[tokio::test]
async fn it_answers_the_core_holding_its_key_and_is_ready_while_cross_seed_answers() {
    let directory = Directory::new("adapter-ready");
    let answering = crossseed(Fake::always(Answer::reply(200, "OK")), &directory);
    let silent = crossseed(Fake::silent(), &directory);

    assert_eq!(
        answered(Arc::clone(&answering), &about_path(), None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        answered(Arc::clone(&answering), &about_path(), Some(&a_key()))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        answered(answering, &ready_path(), Some(&a_key())).await.1,
        b"true"
    );
    assert_eq!(
        answered(silent, &ready_path(), Some(&a_key())).await.1,
        b"false"
    );
}

#[tokio::test]
async fn it_takes_the_results_cross_seed_posts_beside_the_contract() {
    let directory = Directory::new("adapter-results");
    let written = serde_json::json!({ (crate::adapter::TOKEN): "t".repeat(16) }).to_string();
    assert!(std::fs::write(directory.0.join("upstream.json"), written).is_ok());
    let crossseed = crossseed(Fake::silent(), &directory);
    let path = crossseed
        .results()
        .path_for(Instance::Live)
        .unwrap_or_default();
    let Ok(request) = Request::builder()
        .method("POST")
        .uri(path)
        .body(Body::from("{}"))
    else {
        return;
    };
    let Ok(response) = router(a_key(), crossseed).oneshot(request).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn it_answers_every_operation_it_says_it_offers_and_no_other() {
    let directory = Directory::new("adapter-offers");
    let kit = kit(a_key(), crossseed(Fake::silent(), &directory));

    assert_eq!(unborne(&kit, &[]).await, Vec::<String>::new());
}

/// Each refusal of an operation a secret may cross in reaches the core as the adapter said it.
#[tokio::test]
async fn why_an_operation_is_refused_reaches_the_core_in_the_adapters_own_words() {
    let directory = Directory::new("adapter-refusing");
    let made = rusqlite::Connection::open(directory.0.join(crate::crossseed::record::FILE))
        .and_then(|made| made.execute_batch("CREATE TABLE other (id integer);"));
    assert!(made.is_ok());
    let client = serde_json::json!({
        "dry_run": false, "host": "torrent", "port": 1, "protocol": "deluge",
        "credential": { "user-pass": { "username": "lemon", "password": a_key() } },
    });
    let feed = serde_json::json!({ "name": "One", "url": "nowhere", "api_key": a_key() });
    let indexers = serde_json::json!({ "dry_run": false, "indexers": [feed] });
    for (operation, asked, said) in [
        (
            "use_client",
            serde_json::json!({ "given": client }),
            "it adds to qBittorrent or Transmission alone",
        ),
        (
            "use_indexers",
            serde_json::json!({ "given": indexers }),
            "where an indexer's feed is reached is not an address",
        ),
        (
            "credentials",
            serde_json::json!({}),
            "its record could not be read",
        ),
    ] {
        let (_, body) = lemonfiber_adapter_kit::testing::asked(
            router(a_key(), crossseed(Fake::silent(), &directory)),
            "POST",
            &format!("/lemonfiber/torrent.crossseed/v1/{operation}"),
            Some(&a_key()),
            &asked.to_string(),
        )
        .await;
        let body = String::from_utf8(body).unwrap_or_default();
        assert!(body.contains(said), "{operation}: {body}");
    }
}
