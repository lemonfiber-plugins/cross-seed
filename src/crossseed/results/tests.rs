use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt as _;

use super::{
    router, Instance, Outcome, Results, HASHES_MOST, LARGEST, MOST, NAME_LONGEST, PATH,
    PATH_LONGEST,
};
use crate::crossseed::gate::Gate;
use crate::crossseed::testing::Directory;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// The v1 info hash `pair` repeated.
fn hash(pair: &str) -> String {
    pair.repeat(20)
}

/// A way through that nothing takes, telling `results`.
fn gate(results: &Arc<Results>) -> Arc<Gate> {
    let nowhere = Path::new("/nowhere");
    let clients = crate::crossseed::client::faked::clients();
    Arc::new(Gate::new(clients, nowhere, nowhere, Arc::clone(results)))
}

fn posted(result: &str, pairs: &[&str], trackers: &[&str]) -> String {
    let hashes: Vec<String> = pairs.iter().map(|pair| hash(pair)).collect();
    json!({
        "title": "cross-seed",
        "body": "Injected",
        "extra": {
            "event": "RESULTS",
            "name": "Film.2024.1080p",
            "infoHashes": hashes,
            "trackers": trackers,
            "source": "search",
            "result": result,
            "paused": false,
            "decisions": ["MATCH"],
            "searchee": {
                "category": null,
                "tags": null,
                "trackers": null,
                "length": 1,
                "clientHost": "qbittorrent",
                "infoHash": hash("cc"),
                "path": "/data/downloads/complete/movies/Film.2024.1080p",
                "source": "torrentClient"
            }
        }
    })
    .to_string()
}

async fn post(results: &Arc<Results>, path: &str, body: String) -> StatusCode {
    let Ok(request) = Request::builder()
        .method("POST")
        .uri(path)
        .body(Body::from(body))
    else {
        return StatusCode::IM_A_TEAPOT;
    };
    let Ok(response) = router(Arc::clone(results), gate(results))
        .oneshot(request)
        .await;
    response.status()
}

/// The outcomes kept in a directory of their own named `name`, the core having written
/// the token there.
fn tokened(name: &str) -> (Directory, Arc<Results>) {
    let directory = Directory::new(name);
    let written = json!({ "token": TOKEN }).to_string();
    assert!(std::fs::write(directory.0.join("upstream.json"), written).is_ok());
    let results = Arc::new(Results::kept_in(&directory.0));
    (directory, results)
}

/// The path `instance` posts to, empty where the core wrote no token.
fn path(results: &Results, instance: Instance) -> String {
    results.path_for(instance).unwrap_or_default()
}

fn outcome(pair: &str, tracker: &str, result: &str) -> Outcome {
    Outcome {
        info_hash: hash(pair),
        tracker: tracker.to_owned(),
        name: "Film.2024.1080p".to_owned(),
        result: result.to_owned(),
        path: Some("/data/downloads/complete/movies/Film.2024.1080p".to_owned()),
    }
}

#[tokio::test]
async fn each_match_posted_is_held_by_its_info_hash_and_kept_for_a_restarted_adapter() {
    let (directory, results) = tokened("results-kept");
    let live = path(&results, Instance::Live);

    assert_eq!(live, format!("{PATH}/live/{TOKEN}"));
    assert_eq!(
        post(
            &results,
            &live,
            posted("INJECTED", &["AA", "bb"], &["One", "Two"])
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        post(&results, &live, posted("FAILURE", &["cc"], &["Three"])).await,
        StatusCode::NO_CONTENT
    );

    assert_eq!(
        results.of(Instance::Live, &hash("aa")),
        Some(outcome("AA", "One", "INJECTED"))
    );
    assert_eq!(results.of(Instance::Rehearsal, &hash("aa")), None);
    let restarted = Results::kept_in(&directory.0);
    assert_eq!(
        restarted.of(Instance::Live, &hash("cc")),
        Some(outcome("cc", "Three", "FAILURE"))
    );
}

#[tokio::test]
async fn a_match_posted_again_is_held_once_as_it_was_last_posted() {
    let (_directory, results) = tokened("results-again");
    let rehearsal = path(&results, Instance::Rehearsal);

    post(&results, &rehearsal, posted("SAVED", &["aa"], &["One"])).await;
    post(&results, &rehearsal, posted("FAILURE", &["AA"], &["One"])).await;

    assert_eq!(
        results.of(Instance::Rehearsal, &hash("aa")),
        Some(outcome("AA", "One", "FAILURE"))
    );
}

#[tokio::test]
async fn no_more_outcomes_are_held_than_the_most_the_oldest_let_go_first() {
    let (_directory, results) = tokened("results-most");
    let hashes: Vec<String> = (0..=MOST).map(|at| format!("{at:040x}")).collect();
    let live = path(&results, Instance::Live);

    for each in hashes.chunks(HASHES_MOST) {
        let body = json!({
            "extra": {
                "event": "RESULTS",
                "name": "Film.2024.1080p",
                "infoHashes": each,
                "trackers": vec!["One"; each.len()],
                "result": "SAVED",
                "searchee": { "infoHash": null, "path": null }
            }
        });
        assert_eq!(
            post(&results, &live, body.to_string()).await,
            StatusCode::NO_CONTENT
        );
    }

    assert_eq!(results.of(Instance::Live, &format!("{0:040x}", 0)), None);
    assert!(results
        .of(Instance::Live, &format!("{MOST:040x}"))
        .is_some());
}

/// `posted` with each part of its `extra` at a pointer in `changed` set to its value.
fn reshaped(changed: &[(&str, serde_json::Value)]) -> String {
    let mut body: serde_json::Value =
        serde_json::from_str(&posted("INJECTED", &["aa"], &["One"])).unwrap_or_default();
    for (pointer, value) in changed {
        let part = body
            .get_mut("extra")
            .and_then(|extra| extra.pointer_mut(pointer).map(|part| *part = value.clone()));
        assert!(part.is_some(), "{pointer}");
    }
    body.to_string()
}

#[tokio::test]
async fn a_post_with_any_part_out_of_bounds_is_refused_whole_and_nothing_is_cut_short() {
    let (_directory, results) = tokened("results-bounds");
    let live = path(&results, Instance::Live);
    let long = |most: usize| "n".repeat(most + 1);
    let refused = [
        reshaped(&[("/infoHashes", json!(["aa"]))]),
        reshaped(&[("/infoHashes", json!([hash("zz")]))]),
        reshaped(&[("/infoHashes", json!(["a".repeat(41)]))]),
        reshaped(&[("/searchee/infoHash", json!("cc"))]),
        reshaped(&[("/infoHashes", json!(vec![hash("aa"); HASHES_MOST + 1]))]),
        reshaped(&[("/trackers", json!(vec!["One"; HASHES_MOST + 1]))]),
        reshaped(&[("/name", json!(long(NAME_LONGEST)))]),
        reshaped(&[("/result", json!(long(NAME_LONGEST)))]),
        reshaped(&[("/trackers", json!([long(NAME_LONGEST)]))]),
        reshaped(&[("/searchee/path", json!(long(PATH_LONGEST)))]),
    ];

    for body in refused {
        assert_eq!(post(&results, &live, body).await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(results.of(Instance::Live, &hash("aa")), None);
}

#[tokio::test]
async fn a_post_at_every_bound_is_taken_and_a_v2_info_hash_with_it() {
    let (_directory, results) = tokened("results-at-bounds");
    let live = path(&results, Instance::Live);
    let v2 = "Ab".repeat(32);
    let body = reshaped(&[
        ("/infoHashes", json!([v2])),
        ("/trackers", json!(["t".repeat(NAME_LONGEST)])),
        ("/name", json!("n".repeat(NAME_LONGEST))),
        ("/result", json!("r".repeat(NAME_LONGEST))),
        ("/searchee/path", json!("p".repeat(PATH_LONGEST))),
    ]);

    assert_eq!(post(&results, &live, body).await, StatusCode::NO_CONTENT);
    assert!(results.of(Instance::Live, &v2).is_some());
}

#[tokio::test]
async fn a_body_larger_than_the_largest_is_refused_before_it_is_read() {
    let (_directory, results) = tokened("results-largest");
    let live = path(&results, Instance::Live);
    let padded = reshaped(&[("/name", json!("x".repeat(LARGEST)))]);

    assert_eq!(
        post(&results, &live, padded).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(results.of(Instance::Live, &hash("aa")), None);
}

#[tokio::test]
async fn a_post_without_the_token_or_to_no_instance_is_refused_before_it_is_read() {
    let (_directory, results) = tokened("results-refused");

    assert_eq!(
        post(
            &results,
            &format!("{PATH}/live/wrong"),
            posted("INJECTED", &["aa"], &["One"])
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post(
            &results,
            &format!("{PATH}/other/{TOKEN}"),
            posted("INJECTED", &["aa"], &["One"])
        )
        .await,
        StatusCode::NOT_FOUND
    );
    for unread in ["not json".to_owned(), "x".repeat(LARGEST)] {
        assert_eq!(
            post(&results, &format!("{PATH}/live/wrong"), unread).await,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(results.of(Instance::Live, &hash("aa")), None);
}

#[tokio::test]
async fn a_part_cross_seed_never_posts_is_dropped_and_nothing_it_holds_is_kept() {
    let (directory, results) = tokened("results-unknown");
    let live = path(&results, Instance::Live);
    let mut body: serde_json::Value =
        serde_json::from_str(&posted("INJECTED", &["aa"], &["One"])).unwrap_or_default();
    let marked = "never-held-".repeat(8);
    if let Some(extra) = body
        .get_mut("extra")
        .and_then(serde_json::Value::as_object_mut)
    {
        extra.insert("command".to_owned(), json!({ "run": marked }));
    }
    if let Some(top) = body.as_object_mut() {
        top.insert("unasked".to_owned(), json!([marked, { "deep": marked }]));
    }

    assert_eq!(
        post(&results, &live, body.to_string()).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        results.of(Instance::Live, &hash("aa")),
        Some(outcome("aa", "One", "INJECTED"))
    );
    let kept = std::fs::read_to_string(directory.0.join("results-live.json")).unwrap_or_default();
    assert!(kept.contains(&hash("aa")));
    assert!(!kept.contains(&marked));
}

#[tokio::test]
async fn a_body_of_another_shape_is_refused_and_another_event_is_taken_and_ignored() {
    let (_directory, results) = tokened("results-shapes");
    let live = path(&results, Instance::Live);
    let tested = posted("INJECTED", &["aa"], &["One"]).replace("RESULTS", "TEST");

    assert_eq!(
        post(&results, &live, "{}".to_owned()).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(post(&results, &live, tested).await, StatusCode::NO_CONTENT);
    assert_eq!(results.of(Instance::Live, &hash("aa")), None);
}

#[tokio::test]
async fn an_outcome_that_cannot_be_kept_is_answered_as_a_failure() {
    let (directory, results) = tokened("results-unkept");
    let sealed = std::fs::set_permissions(&directory.0, std::fs::Permissions::from_mode(0o500));
    assert!(sealed.is_ok());

    assert_eq!(
        post(
            &results,
            &path(&results, Instance::Live),
            posted("INJECTED", &["aa"], &["One"])
        )
        .await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let opened = std::fs::set_permissions(&directory.0, std::fs::Permissions::from_mode(0o700));
    assert!(opened.is_ok());
}

#[tokio::test]
async fn no_post_is_taken_while_the_core_has_written_no_token() {
    let directory = Directory::new("results-untokened");
    let results = Arc::new(Results::kept_in(&directory.0));

    assert_eq!(results.path_for(Instance::Live), None);
    assert_eq!(
        post(
            &results,
            &format!("{PATH}/live/{TOKEN}"),
            posted("INJECTED", &["aa"], &["One"])
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(results.of(Instance::Live, &hash("aa")), None);
}
