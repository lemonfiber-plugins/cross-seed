//! A torrent client that answers as qBittorrent and as Transmission, over a real socket.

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

use super::Torrent;
use crate::crossseed::torrent::{files, info_hash};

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

/// The client a test asks torrent clients with, keeping no connection between requests.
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
        .route("/api/v2/torrents/info", get(info))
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
    if let Ok(listener) = listener {
        tokio::spawn(async move { axum::serve(listener, router).await });
    }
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
    let named = files(metainfo)
        .and_then(|files| files.into_iter().next())
        .map(|file| (file.path, file.length));
    let (Some((name, size)), Some(info_hash)) = (named, info_hash(metainfo)) else {
        return false;
    };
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

async fn login(body: String) -> Response {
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
    if !signed_in(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let listed: Vec<Value> = within(&client, |held| {
        held.torrents
            .iter()
            .map(|one| {
                json!({
                    "name": one.name, "hash": one.info_hash, "save_path": one.directory,
                    "progress": if one.complete { 1.0 } else { 0.5 }, "size": one.size,
                })
            })
            .collect()
    });
    Json(listed).into_response()
}

/// The part of `body` between `from` and the next `to` after it.
fn between<'a>(body: &'a [u8], from: &[u8], to: &[u8]) -> Option<&'a [u8]> {
    let find = |within: &[u8], what: &[u8]| within.windows(what.len()).position(|at| at == what);
    let rest = body.get(find(body, from)? + from.len()..)?;
    rest.get(..find(rest, to)?)
}

async fn add(State(client): State<Shared>, headers: HeaderMap, body: Bytes) -> StatusCode {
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
        .and_then(|rest| rest.strip_suffix("&deleteFiles=false"));
    match named {
        Some(info_hash) if signed_in(&headers) => {
            let_go(&client, info_hash);
            StatusCode::OK
        }
        _ => StatusCode::BAD_REQUEST,
    }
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
        Some("torrent-get") => {
            let listed: Vec<Value> = within(&client, |held| {
                held.torrents
                    .iter()
                    .map(|one| {
                        json!({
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
