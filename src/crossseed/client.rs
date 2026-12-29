//! The torrent client cross-seed was last handed, asked directly for what a test needs: what
//! it holds, a torrent added, and one taken out again with its files kept.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lemonfiber_ports::service::{Credential, CrossSeedClient};
use serde::Deserialize;
use serde_json::{json, Value};

use super::wiring::{TRANSMISSION, TRANSMISSION_RPC};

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
enum Session {
    /// qBittorrent, with the cookie its login gave.
    Qbittorrent { cookie: String },
    /// Transmission, with the credential it takes and the session it named.
    Transmission { credential: String, id: String },
}

/// A torrent client signed in to.
pub struct TorrentClient {
    web: reqwest::Client,
    origin: String,
    session: Session,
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

/// Whether a share of a torrent is all of it.
fn whole(share: f64) -> bool {
    share >= 1.0
}

/// What is said where the client does not answer.
fn silent(_: reqwest::Error) -> String {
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
                    id: String::new(),
                },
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
        let cookie = match &self.session {
            Session::Qbittorrent { cookie } => cookie.as_str(),
            Session::Transmission { .. } => "",
        };
        let answer = asking
            .header(reqwest::header::COOKIE, cookie)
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
    async fn called(&mut self, method: &str, arguments: &Value) -> Result<Value, String> {
        let body = json!({ "method": method, "arguments": arguments }).to_string();
        let mut answer = self.told(&body).await?;
        if answer.status().as_u16() == NO_SESSION {
            let named = answer
                .headers()
                .get(TRANSMISSION_SESSION)
                .and_then(|named| named.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            if let Session::Transmission { id, .. } = &mut self.session {
                *id = named;
            }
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
        let (credential, id) = match &self.session {
            Session::Transmission { credential, id } => (credential.as_str(), id.as_str()),
            Session::Qbittorrent { .. } => ("", ""),
        };
        self.web
            .post(format!("{}{TRANSMISSION_RPC}", self.origin))
            .header(reqwest::header::AUTHORIZATION, credential)
            .header(TRANSMISSION_SESSION, id)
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
