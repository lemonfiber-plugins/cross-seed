//! Signing in to the torrent client handed, never as often with a wrong password as it shuts out
//! at.

use std::future::Future;
use std::time::Duration;

use lemonfiber_adapter_kit::signing::{CountedBy, Held, Judged, Limits, Signing};
use lemonfiber_ports::service::{Credential, CrossSeedClient};

use super::{silent, Session, TorrentClient, QBITTORRENT_API, TRANSMISSION};

/// How long qBittorrent shuts out an address that signed in wrongly too often.
const SHUT_FOR: Duration = Duration::from_secs(3600);

/// When qBittorrent shuts out whoever asks. It counts by address, for as long as it runs, and
/// forgets once the address signs in.
const LIMITS: Limits = Limits {
    shuts_out_at: 5,
    counted_by: CountedBy::WhoeverAsks,
    counts_for: None,
    forgets_once_taken: true,
    at_once: 1,
    shut_for: SHUT_FOR,
    rates: &[],
};

/// Why a client that refused the username and password is not signed in to.
const REFUSED: &str = "the torrent client refused the username and password";

/// Why a client that shuts the adapter out is not signed in to.
const SHUT: &str = "the torrent client lets nobody sign in for now";

/// Why a client that was shown too many wrong passwords is not shown another.
const FULL: &str = "the torrent client was shown a wrong password as often as it bears, so start \
                    it and cross-seed's adapter again";

/// The torrent clients signed in to over one web client.
pub struct SigningIn {
    web: reqwest::Client,
    signing: Signing,
}

impl SigningIn {
    /// None signed in to yet, each asked over `web`.
    #[must_use]
    pub fn over(web: reqwest::Client) -> Self {
        Self {
            web,
            signing: Signing::new(LIMITS),
        }
    }

    /// What `sending`, which signs in to qBittorrent as `username` with `password`, comes to, read
    /// by `judged`.
    ///
    /// # Errors
    ///
    /// Why it was not signed in to, `sending` then not having run.
    pub async fn presenting<T>(
        &self,
        (username, password): (&str, &str),
        sending: impl Future<Output = T>,
        judged: impl FnOnce(&T) -> Judged,
    ) -> Result<T, &'static str> {
        lemonfiber_adapter_kit::presented(password);
        let account = [username, password];
        let presented = self.signing.presenting(&account, sending, judged).await;
        presented.map_err(|held| match held {
            Held::Refused => REFUSED,
            Held::Shut => SHUT,
            Held::TooOften | Held::Full { .. } => FULL,
        })
    }

    /// `client`, signed in to.
    ///
    /// # Errors
    ///
    /// Why it could not be.
    pub async fn signed_in(&self, client: &CrossSeedClient) -> Result<TorrentClient, String> {
        let Credential::UserPass { username, password } = &client.credential else {
            return Err(
                "it signs in to the torrent client with a username and password".to_owned(),
            );
        };
        let origin = format!("http://{}:{}", client.host, client.port);
        let held = |session: Session| TorrentClient {
            web: self.web.clone(),
            origin: origin.clone(),
            session,
            named: String::new(),
        };
        if client.protocol.0 == TRANSMISSION {
            return Ok(held(Session::transmission(username, password)));
        }
        let login = self
            .web
            .post(format!("{origin}{QBITTORRENT_API}/auth/login"))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(crate::crossseed::form(&[
                ("username", username),
                ("password", password),
            ]))
            .send();
        let answer = self
            .presenting((username, password), login, |answer| {
                answer.as_ref().map_or(Judged::Away, |answer| {
                    judged(answer.status().as_u16(), cookie(answer).is_some())
                })
            })
            .await?
            .map_err(silent)?;
        let cookie = cookie(&answer).ok_or_else(|| match answer.status().as_u16() {
            SHUT_OUT => SHUT,
            _ => REFUSED,
        })?;
        Ok(held(Session::Qbittorrent { cookie }))
    }
}

/// The status qBittorrent answers whoever it shuts out with.
pub const SHUT_OUT: u16 = 403;

/// What qBittorrent answering a sign-in with `status` says of the account, `takes` being whether
/// it opened a session.
#[must_use]
pub fn judged(status: u16, takes: bool) -> Judged {
    match status {
        _ if takes => Judged::Taken,
        200 | 401 => Judged::Refused,
        SHUT_OUT => Judged::Shut,
        _ => Judged::Nothing,
    }
}

/// The cookie `answer` opens a session with.
fn cookie(answer: &reqwest::Response) -> Option<String> {
    let set = answer.headers().get(reqwest::header::SET_COOKIE)?;
    set.to_str().ok()?.split(';').next().map(str::to_owned)
}

#[cfg(test)]
mod tests;
