//! The way through to the torrent client: each cross-seed reaches it here, and no torrent of
//! data that already seeds on its tracker is added.
//!
//! cross-seed is told this adapter as its client, with a secret of its own that the adapter
//! made for it, so what the client is signed in to with stands in no configuration of
//! cross-seed's. Only the calls cross-seed makes are passed on, and to the rehearsal none that
//! changes the client. A torrent is taken only as metainfo, never as an address the client
//! would fetch, and written anew from the fields cross-seed fills in. Where the client does not
//! answer, or it cannot be told whether its data seeds there already, nothing is added.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest as _, Multipart, Path as Segments, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum::routing::post;
use axum::Router;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lemonfiber_adapter_kit::same_secret;
use lemonfiber_adapter_kit::signing::Session;
use lemonfiber_ports::service::CrossSeedClient;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use self::seeding::Seeds;
use super::client::signing::SigningIn;
use super::client::TorrentClient;
use super::record::Record;
use super::results::{Instance, Results};
use super::torrent::{described, Described};
use super::wiring::{Wiring, TRANSMISSION};

pub mod secrets;
pub mod seeding;

/// Where the way through stands on the adapter, before the instance and the protocol.
pub const PATH: &str = "/client";

/// The name each cross-seed signs in with.
pub const NAMED: &str = "cross-seed";

/// The largest call taken, in bytes: a torrent of a very large pack.
const LARGEST: usize = 32 * 1024 * 1024;

/// How long the client is given to answer a call passed on.
pub const PASSED_WITHIN: Duration = Duration::from_secs(300);

/// The calls to qBittorrent passed on for both, each reading only.
const READING: [&str; 5] = [
    "app/version",
    "torrents/categories",
    "torrents/files",
    "torrents/info",
    "torrents/trackers",
];

/// The calls to qBittorrent passed on for the one that adds.
const CHANGING: [&str; 3] = [
    "torrents/createTags",
    "torrents/createCategory",
    "torrents/editCategory",
];

/// The calls to qBittorrent passed on for the one that adds where they name one torrent, never
/// all of them.
const ON_ONE: [&str; 5] = [
    "torrents/recheck",
    "torrents/stop",
    "torrents/pause",
    "torrents/start",
    "torrents/resume",
];

/// The call to qBittorrent that adds a torrent.
const ADDING: &str = "torrents/add";

/// The call to qBittorrent every cross-seed makes as it starts, which its rehearsal is answered
/// without the client being told.
const TAGGING: &str = "torrents/createTags";

/// The fields cross-seed fills in as it adds a torrent, beside the torrent itself.
const FILLED: [&str; 10] = [
    "downloadPath",
    "savepath",
    "autoTMM",
    "category",
    "tags",
    "contentLayout",
    "skip_checking",
    "seedMode",
    "stopped",
    "paused",
];

/// The field cross-seed ends its form with, which says nothing.
const FILLER: &str = "foo";

/// The field the torrent is in.
const TORRENT: &str = "torrents";

/// The calls to Transmission passed on for the one that adds where they name one torrent: one
/// that names none is on all of them.
const ON_ONE_RPC: [&str; 3] = ["torrent-start", "torrent-stop", "torrent-verify"];

/// What cross-seed says as it adds a torrent to Transmission.
const TOLD: [&str; 4] = ["download-dir", "metainfo", "paused", "labels"];

/// What a torrent is refused with, whose data seeds on its tracker already.
pub const DOUBLED: &str = "its data already seeds on this tracker";

/// A form cross-seed fills in to add a torrent.
struct Form {
    /// The torrent's metainfo.
    metainfo: Bytes,
    /// Each other field, by its name.
    fields: Vec<(String, String)>,
}

/// The way through to the torrent client last handed.
pub struct Gate {
    wiring: Wiring,
    clients: Arc<SigningIn>,
    configuration: PathBuf,
    record: Record,
    output: PathBuf,
    results: Arc<Results>,
    opened: Session<Opened>,
}

/// A torrent client signed in to, with what was learned of it: nothing of either is told of
/// another client, or of another account.
#[derive(Clone)]
struct Opened {
    given: CrossSeedClient,
    client: TorrentClient,
    seeds: Arc<Mutex<Seeds>>,
}

impl PartialEq for Opened {
    fn eq(&self, other: &Self) -> bool {
        self.given == other.given && self.client.is_in_the_session_of(&other.client)
    }
}

impl Gate {
    /// The way through to the client kept in `configuration`, signed in to by `clients`, for the
    /// cross-seed whose configuration directory is `live`, refusals told to `results`.
    #[must_use]
    pub fn new(
        clients: Arc<SigningIn>,
        configuration: &Path,
        live: &Path,
        results: Arc<Results>,
    ) -> Self {
        Self {
            wiring: Wiring::in_directory(configuration),
            clients,
            configuration: configuration.to_path_buf(),
            record: Record::in_directory(live),
            output: live.join(super::OUTPUT),
            results,
            opened: Session::default(),
        }
    }

    /// Whether `offered` is the secret made for `instance`.
    fn let_through(&self, instance: Instance, offered: &str) -> bool {
        secrets::of(&self.configuration, instance).is_some_and(|mine| same_secret(&mine, offered))
    }

    /// The client last handed, signed in to: anew where another was handed since, or where
    /// `stale` is the session it let go of.
    async fn opened(&self, stale: Option<&Opened>) -> Result<Opened, String> {
        let given = self.wiring.given().await.client;
        let given = given.ok_or("no torrent client is handed to it")?;
        let account = serde_json::to_string(&given).unwrap_or_default();
        let opening = async {
            let client = self.clients.signed_in(&given).await?;
            let same = stale.filter(|stale| stale.given == given);
            Ok(Opened {
                seeds: same.map(|same| Arc::clone(&same.seeds)).unwrap_or_default(),
                given: given.clone(),
                client,
            })
        };
        self.opened.open(&[&account], stale, opening).await
    }

    /// What qBittorrent answers `call`, given `body` of `kind`, signed in to again where it
    /// let go of the session.
    async fn passed(&self, call: &str, kind: &str, body: Bytes) -> Result<Response, String> {
        let opened = self.opened(None).await?;
        let answer = opened.client.passed(call, kind, body.clone()).await?;
        if answer.status() == StatusCode::FORBIDDEN {
            let anew = self.opened(Some(&opened)).await?;
            return relayed(anew.client.passed(call, kind, body).await?).await;
        }
        relayed(answer).await
    }

    /// Whether the data of `torrent` seeds on its tracker already, as the client `opened` answers
    /// now, `seeds` being what is known of it.
    ///
    /// # Errors
    ///
    /// Why that cannot be told.
    async fn doubled(
        &self,
        opened: &Opened,
        seeds: &mut Seeds,
        torrent: &Described,
    ) -> Result<bool, String> {
        if torrent.hosts.is_empty() {
            return Ok(false);
        }
        let hosts = self
            .record
            .hosts_beside(&torrent.hosts)
            .map_err(|_| "cross-seed's record of its trackers could not be read".to_owned())?;
        let mut client = opened.client.clone();
        match seeds.hold(&mut client, torrent, &hosts).await {
            Err(_) => {
                let mut client = self.opened(Some(opened)).await?.client;
                seeds.hold(&mut client, torrent, &hosts).await
            }
            told => told,
        }
    }

    /// Add the torrent `metainfo` describes by `add`, unless its data seeds on its tracker
    /// already. One is judged at a time, so two of the same data never pass each other.
    ///
    /// # Errors
    ///
    /// Why nothing was added.
    async fn added<A, F>(&self, metainfo: &[u8], add: A) -> Result<Response, String>
    where
        A: FnOnce() -> F,
        F: std::future::Future<Output = Result<(Response, bool), String>>,
    {
        let torrent = described(metainfo).ok_or("it is not a torrent")?;
        let opened = self.opened(None).await?;
        let mut seeds = opened.seeds.lock().await;
        let doubled = self.doubled(&opened, &mut seeds, &torrent).await?;
        self.results.doubled(&torrent.info_hash, doubled).await;
        if doubled {
            return Err(DOUBLED.to_owned());
        }
        let (answer, taken) = add().await?;
        if taken {
            seeds.took(torrent);
        }
        Ok(answer)
    }

    /// Remove the one file cross-seed kept of each torrent refused as doubled, so it is not
    /// tried again every hour: a file in the directory it keeps them in, and only where what
    /// it describes is that very torrent.
    pub async fn let_go(&self) {
        let Ok(mut kept) = tokio::fs::read_dir(&self.output).await else {
            return;
        };
        while let Ok(Some(one)) = kept.next_entry().await {
            let at = one.path();
            let regular = one.file_type().await.is_ok_and(|kind| kind.is_file());
            if !regular || at.extension() != Some("torrent".as_ref()) {
                continue;
            }
            let metainfo = tokio::fs::read(&at).await.unwrap_or_default();
            if described(&metainfo).is_some_and(|one| self.results.is_doubled(&one.info_hash)) {
                let _ = tokio::fs::remove_file(&at).await;
            }
        }
    }
}

/// What the client answered, passed back without a cookie of its own.
async fn relayed(answer: reqwest::Response) -> Result<Response, String> {
    let status = answer.status();
    let kind = answer
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .unwrap_or("text/plain")
        .to_owned();
    let body = answer.bytes().await.map_err(super::client::silent)?;
    Ok((status, [(header::CONTENT_TYPE, kind)], body).into_response())
}

/// Every route of the way through `gate`.
pub fn router(gate: Arc<Gate>) -> Router {
    Router::new()
        .route(
            &format!("{PATH}/{{instance}}/qbittorrent/api/v2/{{*call}}"),
            post(qbittorrent),
        )
        .route(
            &format!("{PATH}/{{instance}}{}", super::wiring::TRANSMISSION_RPC),
            post(transmission),
        )
        .layer(DefaultBodyLimit::max(LARGEST))
        .with_state(gate)
}

/// The value of the header `name`, where there is one.
fn header_of<'h>(headers: &'h HeaderMap, name: &header::HeaderName) -> &'h str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// What `why` nothing was passed on is answered as: a refusal cross-seed does not repeat.
fn unpassed(why: &str) -> Response {
    eprintln!("cross-seed-adapter: a call to the torrent client was not passed on: {why}");
    (StatusCode::CONFLICT, why.to_owned()).into_response()
}

/// One call to qBittorrent.
async fn qbittorrent(
    State(gate): State<Arc<Gate>>,
    Segments((instance, call)): Segments<(String, String)>,
    request: axum::extract::Request,
) -> Response {
    let Some(instance) = Instance::named(&instance) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if call == "auth/login" {
        let Ok(form) = String::from_request(request, &()).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        return signing_in(&gate, instance, &form);
    }
    let cookie = header_of(request.headers(), &header::COOKIE);
    let offered = cookie
        .split(';')
        .find_map(|one| one.trim().strip_prefix("SID="));
    if !offered.is_some_and(|offered| gate.let_through(instance, offered)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let adds = instance == Instance::Live;
    if call == ADDING && adds {
        return adding(&gate, request).await;
    }
    if call == TAGGING && !adds {
        return StatusCode::OK.into_response();
    }
    let one = ON_ONE.contains(&call.as_str());
    let known = READING.contains(&call.as_str());
    if !(known || (adds && (one || CHANGING.contains(&call.as_str())))) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let kind = header_of(request.headers(), &header::CONTENT_TYPE).to_owned();
    let Ok(body) = Bytes::from_request(request, &()).await else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if one && !names_one(&body) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let passed = gate.passed(&format!("/{call}"), &kind, body).await;
    passed.unwrap_or_else(|why| (StatusCode::BAD_GATEWAY, why).into_response())
}

/// Whether `hash` is the info hash of one torrent.
fn is_one(hash: &str) -> bool {
    hash.len() == 40 && hash.bytes().all(|digit| digit.is_ascii_hexdigit())
}

/// Whether the form in `body` names one torrent and says nothing else.
fn names_one(body: &[u8]) -> bool {
    let hash = body.strip_prefix(b"hashes=".as_slice());
    hash.and_then(|hash| std::str::from_utf8(hash).ok())
        .is_some_and(is_one)
}

/// Whether `arguments` name one torrent and say nothing else.
fn names_one_rpc(arguments: &Value) -> bool {
    let Some(said) = arguments.as_object().filter(|said| said.len() == 1) else {
        return false;
    };
    match said.get("ids").and_then(Value::as_array).map(Vec::as_slice) {
        Some([one]) => one.as_str().is_some_and(is_one),
        _ => false,
    }
}

/// Signing in as qBittorrent is signed in to, with the secret made for `instance`.
fn signing_in(gate: &Gate, instance: Instance, form: &str) -> Response {
    let given = |name: &str| {
        reqwest::Url::parse(&format!("http://form/?{form}"))
            .ok()?
            .query_pairs()
            .find(|(named, _)| named == name)
            .map(|(_, value)| value.into_owned())
    };
    let secret = given("password").unwrap_or_default();
    if given("username").as_deref() != Some(NAMED) || !gate.let_through(instance, &secret) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cookie = format!("SID={secret}; HttpOnly; SameSite=Strict; path=/");
    ([(header::SET_COOKIE, cookie)], "Ok.").into_response()
}

/// The form `request` holds, or why it is none cross-seed fills in: it names one torrent, and
/// no field beside those cross-seed fills in.
async fn filled(request: axum::extract::Request) -> Result<Form, String> {
    let unread = |_| "what it adds could not be read".to_owned();
    let mut form = Multipart::from_request(request, &())
        .await
        .map_err(|_| "what it adds could not be read".to_owned())?;
    let (mut metainfo, mut fields) = (None, Vec::new());
    while let Some(field) = form.next_field().await.map_err(unread)? {
        let name = field.name().unwrap_or_default().to_owned();
        if name == TORRENT && metainfo.is_none() {
            metainfo = Some(field.bytes().await.map_err(unread)?);
        } else if FILLED.contains(&name.as_str()) {
            fields.push((name, field.text().await.map_err(unread)?));
        } else if name != FILLER {
            return Err("it adds with a field cross-seed does not fill in".to_owned());
        }
    }
    let metainfo = metainfo.ok_or("it adds no torrent")?;
    Ok(Form { metainfo, fields })
}

/// A torrent added to qBittorrent.
async fn adding(gate: &Gate, request: axum::extract::Request) -> Response {
    let form = match filled(request).await {
        Ok(form) => form,
        Err(why) => return unpassed(&why),
    };
    let Form { metainfo, fields } = form;
    let added = gate
        .added(&metainfo, || async {
            let opened = gate.opened(None).await?;
            let mut answer = opened.client.adds(&metainfo, &fields).await?;
            if answer.status() == StatusCode::FORBIDDEN {
                let anew = gate.opened(Some(&opened)).await?;
                answer = anew.client.adds(&metainfo, &fields).await?;
            }
            let taken = answer.status().is_success();
            Ok((relayed(answer).await?, taken))
        })
        .await;
    added.unwrap_or_else(|why| unpassed(&why))
}

/// Whether `arguments` add a torrent as cross-seed does: its metainfo, and nothing the client
/// would fetch.
fn told(arguments: &Value) -> Option<Vec<u8>> {
    let said = arguments.as_object()?;
    if said.keys().any(|name| !TOLD.contains(&name.as_str())) {
        return None;
    }
    let metainfo = arguments.get("metainfo").and_then(Value::as_str)?;
    STANDARD.decode(metainfo).ok()
}

/// One call to Transmission.
async fn transmission(
    State(gate): State<Arc<Gate>>,
    Segments(instance): Segments<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(instance) = Instance::named(&instance) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let offered = header_of(&headers, &header::AUTHORIZATION)
        .strip_prefix("Basic ")
        .and_then(|pair| STANDARD.decode(pair).ok())
        .and_then(|pair| String::from_utf8(pair).ok())
        .and_then(|pair| pair.strip_prefix(&format!("{NAMED}:")).map(str::to_owned));
    if !offered.is_some_and(|offered| gate.let_through(instance, &offered)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
    let method = asked
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let nothing = json!({});
    let arguments = asked.get("arguments").unwrap_or(&nothing);
    let adds = instance == Instance::Live;
    let answered = match method {
        "session-get" => calling(&gate, method, &nothing).await.map(|_| json!({})),
        "torrent-get" => calling(&gate, method, arguments).await,
        "torrent-add" if adds => return adding_rpc(&gate, arguments).await,
        _ if adds && ON_ONE_RPC.contains(&method) && names_one_rpc(arguments) => {
            calling(&gate, method, arguments).await
        }
        _ => Err("it is no call cross-seed makes".to_owned()),
    };
    said(answered)
}

/// What Transmission answers `method` given `arguments`.
async fn calling(gate: &Gate, method: &str, arguments: &Value) -> Result<Value, String> {
    let mut client = gate.opened(None).await?.client;
    client.called(method, arguments).await
}

/// What `answered` is said as, in Transmission's words.
fn said(answered: Result<Value, String>) -> Response {
    let (result, arguments) = match answered {
        Ok(arguments) => ("success".to_owned(), arguments),
        Err(why) => {
            eprintln!("cross-seed-adapter: the torrent client did nothing: {why}");
            (why, json!({}))
        }
    };
    axum::Json(json!({ "result": result, "arguments": arguments })).into_response()
}

/// A torrent added to Transmission.
async fn adding_rpc(gate: &Gate, arguments: &Value) -> Response {
    let Some(metainfo) = told(arguments) else {
        return said(Err("it adds no torrent as cross-seed does".to_owned()));
    };
    let added = gate
        .added(&metainfo, || async {
            let answer = calling(gate, "torrent-add", arguments).await?;
            Ok((said(Ok(answer)), true))
        })
        .await;
    added.unwrap_or_else(|why| said(Err(why)))
}

/// Where `instance` reaches a client of `protocol` through the adapter, with its secret.
#[must_use]
pub fn reached_at(protocol: &str, instance: Instance, secret: &str) -> String {
    let at = crate::adapter::REACHED_AT.trim_start_matches("http://");
    let path = if protocol == TRANSMISSION {
        super::wiring::TRANSMISSION_RPC
    } else {
        "/qbittorrent"
    };
    format!(
        "http://{NAMED}:{secret}@{at}{PATH}/{}{path}",
        instance.segment()
    )
}

#[cfg(test)]
mod tests;
