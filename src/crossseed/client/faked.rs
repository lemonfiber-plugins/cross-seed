//! A torrent client that answers as qBittorrent and as Transmission, over a real socket.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lemonfiber_ports::service::{Credential, CrossSeedClient, Protocol};
use serde_json::{json, Value};

use super::signing::SigningIn;
use super::Torrent;
use crate::crossseed::torrent::{described, Described};

/// The session either client names.
const SESSION: &str = "a-session";

/// The username either client takes.
pub const USERNAME: &str = "operator";

/// The password either client takes.
pub const PASSWORD: &str = "a-password";

/// What the client holds, and how it behaves.
#[derive(Default)]
pub struct Holding {
    /// Each torrent it holds.
    pub torrents: Vec<Torrent>,
    /// The name of each torrent added, in order.
    pub added: Vec<String>,
    /// Whether it never holds the whole of what is added.
    pub stalls: bool,
    /// Whether it keeps what it is told to remove.
    pub keeps: bool,
    /// Whether it refuses what is added.
    pub refuses: bool,
    /// What it knows more of a torrent, by its info hash.
    pub about: BTreeMap<String, About>,
    /// Whether it lists the trackers of a torrent beside it.
    pub lists: bool,
    /// How many calls it answers as though it let go of the session.
    pub forgets: usize,
    /// Each call it took, in order.
    pub calls: Vec<String>,
}

/// What the client knows more of a torrent.
#[derive(Clone, Default)]
pub struct About {
    /// The address of each tracker it names.
    pub trackers: Vec<String>,
    /// The size of each file.
    pub sizes: Vec<u64>,
    /// Its tag, or none.
    pub tag: String,
}

/// Hold a torrent of files of `sizes`, on the tracker at `tracker`, as `info_hash`.
pub fn seeds(client: &Shared, info_hash: &str, tracker: &str, sizes: &[u64]) {
    let about = About {
        trackers: vec!["** [DHT] **".to_owned(), tracker.to_owned()],
        sizes: sizes.to_vec(),
        tag: String::new(),
    };
    within(client, |held| {
        held.about.insert(info_hash.to_owned(), about);
        held.torrents
            .push(whole("held", info_hash, "/data", sizes.iter().sum()));
    });
}

/// A client as a test reads and scripts it.
pub type Shared = Arc<Mutex<Holding>>;

/// What `client` holds now, for a test to read or change.
pub fn within<T>(client: &Shared, read: impl FnOnce(&mut Holding) -> T) -> T {
    read(&mut client.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A whole torrent named `name` of `size` bytes, saved in `directory`.
pub fn whole(name: &str, info_hash: &str, directory: &str, size: u64) -> Torrent {
    Torrent {
        name: name.to_owned(),
        info_hash: info_hash.to_owned(),
        directory: directory.to_owned(),
        complete: true,
        size,
    }
}

/// Torrent clients none of which is signed in to yet.
pub fn clients() -> Arc<SigningIn> {
    Arc::new(SigningIn::over(web()))
}

/// The web client a test asks torrent clients over, keeping no connection between requests.
pub fn web() -> reqwest::Client {
    lemonfiber_adapter_kit::web::client_builder()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap_or_default()
}

/// The torrent client speaking `protocol` that answers from `client`, as it is handed.
pub async fn answering(protocol: &str, client: &Shared) -> CrossSeedClient {
    let router = Router::new()
        .route("/api/v2/auth/login", post(login))
        .route("/api/v2/app/version", post(version))
        .route("/api/v2/torrents/info", get(info).post(info))
        .route("/api/v2/torrents/trackers", post(trackers))
        .route("/api/v2/torrents/files", post(sizes))
        .route("/api/v2/torrents/recheck", post(version))
        .route("/api/v2/torrents/add", post(add))
        .route("/api/v2/torrents/delete", post(delete))
        .route("/transmission/rpc", post(rpc))
        .with_state(Arc::clone(client));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let port = listener
        .as_ref()
        .ok()
        .and_then(|listener| listener.local_addr().ok())
        .map_or(0, |at| at.port());
    let _ =
        listener.map(|listener| tokio::spawn(async move { axum::serve(listener, router).await }));
    CrossSeedClient {
        dry_run: false,
        host: "127.0.0.1".to_owned(),
        port,
        protocol: Protocol(protocol.to_owned()),
        credential: Credential::UserPass {
            username: USERNAME.to_owned(),
            password: PASSWORD.to_owned(),
        },
    }
}

/// Hold the torrent `metainfo` describes, its data in `directory`, unless the client refuses.
fn took(client: &Shared, metainfo: &[u8], directory: &str) -> bool {
    let torrent = described(metainfo);
    torrent.is_some_and(|torrent| holds(client, torrent, directory))
}

/// Hold `torrent`, its data in `directory`, unless the client refuses.
fn holds(client: &Shared, torrent: Described, directory: &str) -> bool {
    let size = torrent.files.iter().map(|file| file.length).sum();
    let name = torrent.files.into_iter().next().map(|file| file.path);
    let (name, info_hash) = (name.unwrap_or_default(), torrent.info_hash);
    within(client, |held| {
        if held.refuses {
            return false;
        }
        held.added.push(name.clone());
        held.torrents.push(Torrent {
            complete: !held.stalls,
            ..whole(&name, &info_hash, directory, size)
        });
        true
    })
}

/// Let go of the torrent `info_hash` names, unless the client keeps it.
fn let_go(client: &Shared, info_hash: &str) {
    within(client, |held| {
        if !held.keeps {
            held.torrents.retain(|one| one.info_hash != info_hash);
        }
    });
}

async fn login(State(client): State<Shared>, body: String) -> Response {
    noted(&client, "login");
    if body == format!("username={USERNAME}&password={PASSWORD}") {
        let cookie = [("set-cookie", format!("SID={SESSION}; HttpOnly; path=/"))];
        return (StatusCode::NO_CONTENT, cookie).into_response();
    }
    (StatusCode::OK, "Fails.").into_response()
}

fn signed_in(headers: &HeaderMap) -> bool {
    headers
        .get("cookie")
        .is_some_and(|cookie| cookie == &format!("SID={SESSION}"))
}

async fn info(State(client): State<Shared>, headers: HeaderMap) -> Response {
    if !signed_in(&headers) || forgot(&client, "info") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let listed: Vec<Value> = within(&client, |held| {
        held.torrents
            .iter()
            .map(|one| {
                let about = held.about.get(&one.info_hash).cloned().unwrap_or_default();
                let mut listed = json!({
                    "name": one.name, "hash": one.info_hash, "save_path": one.directory,
                    "progress": if one.complete { 1.0 } else { 0.5 }, "size": one.size,
                    "tags": about.tag,
                });
                if let (true, Some(listed)) = (held.lists, listed.as_object_mut()) {
                    listed.insert("trackers".to_owned(), addresses(&about, "url"));
                }
                listed
            })
            .collect()
    });
    Json(listed).into_response()
}

/// Note `call` as one the client took.
fn noted(client: &Shared, call: &str) {
    within(client, |held| held.calls.push(call.to_owned()));
}

/// Whether the client answers this `call`, which it notes, as though it let go of the session.
fn forgot(client: &Shared, call: &str) -> bool {
    noted(client, call);
    within(client, |held| {
        let forgets = held.forgets > 0;
        held.forgets = held.forgets.saturating_sub(1);
        forgets
    })
}

/// The address of each tracker of a torrent, each under `named`.
fn addresses(about: &About, named: &str) -> Value {
    about
        .trackers
        .iter()
        .map(|at| json!({ named: at }))
        .collect()
}

/// What the client knows of the torrent `body` names by its hash.
fn asked_about(client: &Shared, body: &str) -> About {
    let named = body.strip_prefix("hash=").unwrap_or_default();
    within(client, |held| held.about.get(named).cloned()).unwrap_or_default()
}

async fn version(State(client): State<Shared>, headers: HeaderMap) -> Response {
    if !signed_in(&headers) || forgot(&client, "called") {
        return StatusCode::FORBIDDEN.into_response();
    }
    ([("set-cookie", "SID=another")], "v5.3.1").into_response()
}

async fn trackers(State(client): State<Shared>, body: String) -> Json<Value> {
    let _ = forgot(&client, "trackers");
    Json(addresses(&asked_about(&client, &body), "url"))
}

async fn sizes(State(client): State<Shared>, body: String) -> Json<Value> {
    let _ = forgot(&client, "files");
    let about = asked_about(&client, &body);
    Json(
        about
            .sizes
            .iter()
            .map(|size| json!({ "size": size }))
            .collect(),
    )
}

/// The part of `body` between `from` and the next `to` after it.
fn between<'a>(body: &'a [u8], from: &[u8], to: &[u8]) -> Option<&'a [u8]> {
    let find = |within: &[u8], what: &[u8]| within.windows(what.len()).position(|at| at == what);
    let rest = body.get(find(body, from)? + from.len()..)?;
    rest.get(..find(rest, to)?)
}

async fn add(State(client): State<Shared>, headers: HeaderMap, body: Bytes) -> StatusCode {
    if forgot(&client, "add") {
        return StatusCode::FORBIDDEN;
    }
    let directory = between(&body, b"name=\"savepath\"\r\n\r\n", b"\r\n")
        .map(|at| String::from_utf8_lossy(at).into_owned());
    let metainfo = between(&body, b"application/x-bittorrent\r\n\r\n", b"\r\n--");
    match (signed_in(&headers), directory, metainfo) {
        (true, Some(directory), Some(metainfo)) if took(&client, metainfo, &directory) => {
            StatusCode::OK
        }
        _ => StatusCode::CONFLICT,
    }
}

async fn delete(State(client): State<Shared>, headers: HeaderMap, body: String) -> StatusCode {
    let named = body
        .strip_prefix("hashes=")
        .and_then(|rest| rest.strip_suffix("&deleteFiles=false"))
        .filter(|_| signed_in(&headers));
    named.map_or(StatusCode::BAD_REQUEST, |info_hash| {
        let_go(&client, info_hash);
        StatusCode::OK
    })
}

async fn rpc(State(client): State<Shared>, headers: HeaderMap, body: String) -> Response {
    let pair = STANDARD.encode(format!("{USERNAME}:{PASSWORD}"));
    if headers
        .get("authorization")
        .is_none_or(|given| given != &format!("Basic {pair}"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers
        .get(super::TRANSMISSION_SESSION)
        .is_none_or(|given| given != SESSION)
    {
        return (
            StatusCode::CONFLICT,
            [(super::TRANSMISSION_SESSION, SESSION)],
        )
            .into_response();
    }
    let asked: Value = serde_json::from_str(&body).unwrap_or_default();
    let given = |name: &str| asked.pointer(&format!("/arguments/{name}")).cloned();
    let text = |name: &str| given(name).and_then(|one| one.as_str().map(str::to_owned));
    let (result, arguments) = match asked.get("method").and_then(Value::as_str) {
        Some("torrent-get") if text("fields/0").as_deref() == Some("files") => {
            let named = format!("hash={}", text("ids/0").unwrap_or_default());
            let about = asked_about(&client, &named);
            let files: Vec<Value> = about
                .sizes
                .iter()
                .map(|size| json!({ "length": size, "name": "one" }))
                .collect();
            ("success", json!({ "torrents": [{ "files": files }] }))
        }
        Some("session-get" | "torrent-verify") => ("success", json!({ "rpc-username": USERNAME })),
        Some("torrent-get") => {
            let listed: Vec<Value> = within(&client, |held| {
                held.torrents
                    .iter()
                    .map(|one| {
                        let about = held.about.get(&one.info_hash).cloned().unwrap_or_default();
                        json!({
                            "trackers": addresses(&about, "announce"), "labels": [about.tag],
                            "leftUntilDone": if one.complete { 0 } else { one.size / 2 },
                            "metadataPercentComplete": 1.0,
                            "name": one.name, "hashString": one.info_hash,
                            "downloadDir": one.directory, "totalSize": one.size,
                            "percentDone": if one.complete { 1.0 } else { 0.5 },
                        })
                    })
                    .collect()
            });
            ("success", json!({ "torrents": listed }))
        }
        Some("torrent-add") => {
            let metainfo = STANDARD.decode(text("metainfo").unwrap_or_default());
            let directory = text("download-dir").unwrap_or_default();
            let taken = took(&client, &metainfo.unwrap_or_default(), &directory);
            (if taken { "success" } else { "invalid" }, json!({}))
        }
        Some("torrent-remove") if given("delete-local-data") == Some(Value::Bool(false)) => {
            let_go(&client, &text("ids/0").unwrap_or_default());
            ("success", json!({}))
        }
        _ => ("unknown method", json!({})),
    };
    Json(json!({ "result": result, "arguments": arguments })).into_response()
}
