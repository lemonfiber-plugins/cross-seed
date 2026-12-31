//! The torrent client cross-seed was last handed, asked directly for what a test needs: what
//! it holds, a torrent added, and one taken out again with its files kept.

use std::collections::BTreeSet;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lemonfiber_ports::service::{Credential, CrossSeedClient};
use serde::Deserialize;
use serde_json::{json, Value};

use super::gate::seeding::Seeding;
use super::torrent::host;
use super::wiring::{TRANSMISSION, TRANSMISSION_RPC};

/// The tag cross-seed puts on each torrent it adds.
const TAG: &str = "cross-seed";

/// Where qBittorrent answers its API.
const QBITTORRENT_API: &str = "/api/v2";

/// The header Transmission names the session it takes requests in with.
const TRANSMISSION_SESSION: &str = "X-Transmission-Session-Id";

/// The status Transmission answers a request outside a session with, naming one.
const NO_SESSION: u16 = 409;

/// The boundary between the parts of the form qBittorrent takes a torrent in, which no part
/// of a torrent made here holds.
const BOUNDARY: &str = "lemonfiber-test-torrent-boundary";

/// One torrent the client holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Torrent {
    /// Its name.
    pub name: String,
    /// Its info hash.
    pub info_hash: String,
    /// The directory it is saved in.
    pub directory: String,
    /// Whether the client holds every piece.
    pub complete: bool,
    /// Its size in bytes.
    pub size: u64,
}

/// How the client is asked, once signed in to.
#[derive(Clone)]
enum Session {
    /// qBittorrent, with the cookie its login gave.
    Qbittorrent { cookie: String },
    /// Transmission, with the credential it takes.
    Transmission { credential: String },
}

/// A torrent client signed in to.
#[derive(Clone)]
pub struct TorrentClient {
    web: reqwest::Client,
    origin: String,
    session: Session,
    /// The session Transmission named last; empty where it named none.
    named: String,
}

/// One torrent as qBittorrent lists it.
#[derive(Deserialize)]
struct Listed {
    name: String,
    hash: String,
    save_path: String,
    progress: f64,
    #[serde(default)]
    size: u64,
}

/// One torrent as Transmission lists it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Got {
    name: String,
    hash_string: String,
    download_dir: String,
    percent_done: f64,
    #[serde(default)]
    total_size: u64,
}

/// One torrent as qBittorrent lists it, as far as telling a doubled one asks for it.
#[derive(Deserialize)]
struct Standing {
    hash: String,
    size: u64,
    progress: f64,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    trackers: Option<Vec<Tracker>>,
}

impl Standing {
    fn seeding(self) -> Seeding {
        let tagged = self.tags.split(',').any(|tag| tag.trim() == TAG);
        Seeding {
            info_hash: self.hash,
            size: self.size,
            seeds: whole(self.progress) || tagged,
            hosts: self.trackers.as_deref().map(hosts),
        }
    }
}

/// One torrent as Transmission lists it, as far as telling a doubled one asks for it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    hash_string: String,
    total_size: u64,
    left_until_done: u64,
    metadata_percent_complete: f64,
    #[serde(default)]
    labels: Vec<String>,
    trackers: Vec<Tracker>,
}

impl Listing {
    fn seeding(self) -> Seeding {
        let tagged = self.labels.iter().any(|label| label == TAG);
        let done = self.left_until_done == 0 && whole(self.metadata_percent_complete);
        Seeding {
            info_hash: self.hash_string,
            size: self.total_size,
            seeds: done || tagged,
            hosts: Some(hosts(&self.trackers)),
        }
    }
}

/// One tracker as either client lists it.
#[derive(Deserialize)]
struct Tracker {
    #[serde(alias = "announce")]
    url: String,
}

/// One file as either client lists it.
#[derive(Deserialize)]
struct Sized {
    #[serde(alias = "length")]
    size: u64,
}

/// The host of each of `trackers`.
fn hosts(trackers: &[Tracker]) -> BTreeSet<String> {
    trackers.iter().filter_map(|one| host(&one.url)).collect()
}

/// Whether a share of a torrent is all of it.
fn whole(share: f64) -> bool {
    share >= 1.0
}

/// What is said where the client does not answer.
#[must_use]
pub fn silent(_: reqwest::Error) -> String {
    "the torrent client did not answer".to_owned()
}

impl TorrentClient {
    /// `client`, signed in to over `web`.
    ///
    /// # Errors
    ///
    /// Why it could not be.
    pub async fn signed_in(web: reqwest::Client, client: &CrossSeedClient) -> Result<Self, String> {
        let Credential::UserPass { username, password } = &client.credential else {
            return Err(
                "it signs in to the torrent client with a username and password".to_owned(),
            );
        };
        let origin = format!("http://{}:{}", client.host, client.port);
        if client.protocol.0 == TRANSMISSION {
            let pair = STANDARD.encode(format!("{username}:{password}"));
            return Ok(Self {
                web,
                origin,
                session: Session::Transmission {
                    credential: format!("Basic {pair}"),
                },
                named: String::new(),
            });
        }
        let answer = web
            .post(format!("{origin}{QBITTORRENT_API}/auth/login"))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(super::form(&[
                ("username", username),
                ("password", password),
            ]))
            .send()
            .await
            .map_err(silent)?;
        let cookie = answer
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .and_then(|set| set.to_str().ok())
            .and_then(|set| set.split(';').next())
            .map(str::to_owned)
            .ok_or("the torrent client refused the username and password")?;
        Ok(Self {
            web,
            origin,
            session: Session::Qbittorrent { cookie },
            named: String::new(),
        })
    }

    /// Every torrent the client holds.
    ///
    /// # Errors
    ///
    /// Why they could not be read.
    pub async fn held(&mut self) -> Result<Vec<Torrent>, String> {
        let unread = |_| "what the torrent client holds could not be read".to_owned();
        if matches!(self.session, Session::Qbittorrent { .. }) {
            let listed = self.asked("/torrents/info", String::new(), None).await?;
            let listed: Vec<Listed> = serde_json::from_str(&listed).map_err(unread)?;
            return Ok(listed
                .into_iter()
                .map(|one| Torrent {
                    name: one.name,
                    info_hash: one.hash,
                    directory: one.save_path,
                    complete: whole(one.progress),
                    size: one.size,
                })
                .collect());
        }
        let fields =
            json!({ "fields": ["name", "hashString", "downloadDir", "percentDone", "totalSize"] });
        let mut answered = self.called("torrent-get", &fields).await?;
        let got = answered
            .get_mut("torrents")
            .map(Value::take)
            .unwrap_or_default();
        let got: Vec<Got> = serde_json::from_value(got).map_err(unread)?;
        Ok(got
            .into_iter()
            .map(|one| Torrent {
                name: one.name,
                info_hash: one.hash_string,
                directory: one.download_dir,
                complete: whole(one.percent_done),
                size: one.total_size,
            })
            .collect())
    }

    /// Add the torrent `metainfo` describes, its data in `directory`.
    ///
    /// # Errors
    ///
    /// Why the client did not take it.
    pub async fn add(&mut self, metainfo: &[u8], directory: &str) -> Result<(), String> {
        if matches!(self.session, Session::Qbittorrent { .. }) {
            let kind = format!("multipart/form-data; boundary={BOUNDARY}");
            let form = multipart(metainfo, directory);
            return self
                .asked("/torrents/add", form, Some(kind))
                .await
                .map(drop);
        }
        let given = json!({
            "metainfo": STANDARD.encode(metainfo),
            "download-dir": directory,
            "paused": false,
        });
        self.called("torrent-add", &given).await.map(drop)
    }

    /// Take the torrent `info_hash` names out of the client, keeping its files; nothing where
    /// the client does not hold it.
    ///
    /// # Errors
    ///
    /// Why it could not be.
    pub async fn remove(&mut self, info_hash: &str) -> Result<(), String> {
        if matches!(self.session, Session::Qbittorrent { .. }) {
            let form = super::form(&[("hashes", info_hash), ("deleteFiles", "false")]);
            let kind = "application/x-www-form-urlencoded".to_owned();
            return self
                .asked("/torrents/delete", form, Some(kind))
                .await
                .map(drop);
        }
        let given = json!({ "ids": [info_hash], "delete-local-data": false });
        self.called("torrent-remove", &given).await.map(drop)
    }

    /// Each torrent the client holds, as far as telling a doubled one asks for it.
    ///
    /// # Errors
    ///
    /// Why they could not be read.
    pub async fn seeding(&mut self) -> Result<Vec<Seeding>, String> {
        let unread = |_| "what the torrent client holds could not be read".to_owned();
        if matches!(self.session, Session::Qbittorrent { .. }) {
            let form = super::form(&[("includeTrackers", "true")]);
            let kind = "application/x-www-form-urlencoded".to_owned();
            let listed = self.asked("/torrents/info", form, Some(kind)).await?;
            let listed: Vec<Standing> = serde_json::from_str(&listed).map_err(unread)?;
            return Ok(listed.into_iter().map(Standing::seeding).collect());
        }
        let fields = json!({ "fields": [
            "hashString", "totalSize", "leftUntilDone", "metadataPercentComplete", "labels",
            "trackers",
        ] });
        let mut answered = self.called("torrent-get", &fields).await?;
        let got = answered
            .get_mut("torrents")
            .map(Value::take)
            .unwrap_or_default();
        let got: Vec<Listing> = serde_json::from_value(got).map_err(unread)?;
        Ok(got.into_iter().map(Listing::seeding).collect())
    }

    /// The host of each tracker the torrent `info_hash` names.
    ///
    /// # Errors
    ///
    /// Why they could not be read.
    pub async fn trackers(&mut self, info_hash: &str) -> Result<BTreeSet<String>, String> {
        let form = super::form(&[("hash", info_hash)]);
        let kind = "application/x-www-form-urlencoded".to_owned();
        let listed = self.asked("/torrents/trackers", form, Some(kind)).await?;
        let listed: Vec<Tracker> = serde_json::from_str(&listed)
            .map_err(|_| "the trackers of a torrent could not be read".to_owned())?;
        Ok(hosts(&listed))
    }

    /// The size of each file of the torrent `info_hash`.
    ///
    /// # Errors
    ///
    /// Why they could not be read.
    pub async fn sizes(&mut self, info_hash: &str) -> Result<Vec<u64>, String> {
        let unread = |_| "the files of a torrent could not be read".to_owned();
        let files: Vec<Sized> = if matches!(self.session, Session::Qbittorrent { .. }) {
            let form = super::form(&[("hash", info_hash)]);
            let kind = "application/x-www-form-urlencoded".to_owned();
            let listed = self.asked("/torrents/files", form, Some(kind)).await?;
            serde_json::from_str(&listed).map_err(unread)?
        } else {
            let asked = json!({ "ids": [info_hash], "fields": ["files"] });
            let mut answered = self.called("torrent-get", &asked).await?;
            let files = answered
                .pointer_mut("/torrents/0/files")
                .map(Value::take)
                .unwrap_or_default();
            serde_json::from_value(files).map_err(unread)?
        };
        Ok(files.into_iter().map(|file| file.size).collect())
    }

    /// What qBittorrent answers `body`, sent as `kind` to `path`, whatever it answers.
    ///
    /// # Errors
    ///
    /// That it did not answer.
    pub async fn passed(
        &self,
        path: &str,
        kind: &str,
        body: impl Into<reqwest::Body>,
    ) -> Result<reqwest::Response, String> {
        self.web
            .post(format!("{}{QBITTORRENT_API}{path}", self.origin))
            .header(reqwest::header::CONTENT_TYPE, kind)
            .header(reqwest::header::COOKIE, self.shown())
            .timeout(super::gate::PASSED_WITHIN)
            .body(body)
            .send()
            .await
            .map_err(silent)
    }

    /// What qBittorrent answers the torrent `metainfo` describes, added with `fields`.
    ///
    /// # Errors
    ///
    /// That it did not answer.
    pub async fn adds(
        &self,
        metainfo: &[u8],
        fields: &[(String, String)],
    ) -> Result<reqwest::Response, String> {
        let torrent = reqwest::multipart::Part::bytes(metainfo.to_vec())
            .file_name("cross-seed.torrent")
            .mime_str("application/x-bittorrent")
            .map_err(silent)?;
        let form = fields
            .iter()
            .fold(reqwest::multipart::Form::new(), |form, (name, value)| {
                form.text(name.clone(), value.clone())
            })
            .part("torrents", torrent);
        self.web
            .post(format!("{}{QBITTORRENT_API}/torrents/add", self.origin))
            .header(reqwest::header::COOKIE, self.shown())
            .timeout(super::gate::PASSED_WITHIN)
            .multipart(form)
            .send()
            .await
            .map_err(silent)
    }

    /// What the client is shown with each call: qBittorrent's cookie, or the credential
    /// Transmission takes.
    fn shown(&self) -> &str {
        match &self.session {
            Session::Qbittorrent { cookie: shown }
            | Session::Transmission { credential: shown } => shown,
        }
    }

    /// What qBittorrent answers at `path`: `body` sent as `kind`, or read where there is none.
    async fn asked(
        &self,
        path: &str,
        body: impl Into<reqwest::Body>,
        kind: Option<String>,
    ) -> Result<String, String> {
        let at = format!("{}{QBITTORRENT_API}{path}", self.origin);
        let asking = match kind {
            Some(kind) => self.web.post(at).header("Content-Type", kind).body(body),
            None => self.web.get(at),
        };
        let answer = asking
            .header(reqwest::header::COOKIE, self.shown())
            .send()
            .await
            .map_err(silent)?;
        let status = answer.status();
        if !status.is_success() {
            return Err(format!("the torrent client answered {}", status.as_u16()));
        }
        answer.text().await.map_err(silent)
    }

    /// What Transmission answers `method` given `arguments`, asked again in the session it
    /// names where it was asked outside one.
    ///
    /// # Errors
    ///
    /// Why it did not.
    pub async fn called(&mut self, method: &str, arguments: &Value) -> Result<Value, String> {
        let body = json!({ "method": method, "arguments": arguments }).to_string();
        let mut answer = self.told(&body).await?;
        if answer.status().as_u16() == NO_SESSION {
            answer
                .headers()
                .get(TRANSMISSION_SESSION)
                .and_then(|named| named.to_str().ok())
                .unwrap_or_default()
                .clone_into(&mut self.named);
            answer = self.told(&body).await?;
        }
        let status = answer.status();
        if !status.is_success() {
            return Err(format!("the torrent client answered {}", status.as_u16()));
        }
        let text = answer.text().await.map_err(silent)?;
        let mut said: Value = serde_json::from_str(&text).unwrap_or_default();
        if said.get("result").and_then(Value::as_str) != Some("success") {
            return Err(format!("the torrent client refused {method}"));
        }
        Ok(said
            .get_mut("arguments")
            .map(Value::take)
            .unwrap_or_default())
    }

    /// `body` sent to Transmission in the session held.
    async fn told(&self, body: &str) -> Result<reqwest::Response, String> {
        self.web
            .post(format!("{}{TRANSMISSION_RPC}", self.origin))
            .header(reqwest::header::AUTHORIZATION, self.shown())
            .header(TRANSMISSION_SESSION, &self.named)
            .body(body.to_owned())
            .send()
            .await
            .map_err(silent)
    }
}

/// The form qBittorrent takes the torrent `metainfo` describes in, its data in `directory`.
fn multipart(metainfo: &[u8], directory: &str) -> Vec<u8> {
    let mut form = Vec::new();
    for (name, value) in [("savepath", directory), ("autoTMM", "false")] {
        form.extend(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .into_bytes(),
        );
    }
    form.extend(
        format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"torrents\"; \
             filename=\"test.torrent\"\r\nContent-Type: application/x-bittorrent\r\n\r\n"
        )
        .into_bytes(),
    );
    form.extend(metainfo);
    form.extend(format!("\r\n--{BOUNDARY}--\r\n").into_bytes());
    form
}

#[cfg(test)]
pub(crate) mod faked;
#[cfg(test)]
mod tests;
