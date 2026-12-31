use lemonfiber_adapter_kit::signing::Judged;
use lemonfiber_ports::service::{Credential, CrossSeedClient};

use super::{judged, FULL, REFUSED, SHUT, SHUT_OUT};
use crate::crossseed::client::faked::{answering, clients, within, Shared, USERNAME};
use crate::crossseed::wiring::QBITTORRENT;

/// `client` with `password` in place of its own.
fn under(client: &CrossSeedClient, password: &str) -> CrossSeedClient {
    CrossSeedClient {
        credential: Credential::UserPass {
            username: USERNAME.to_owned(),
            password: password.to_owned(),
        },
        ..client.clone()
    }
}

#[tokio::test]
async fn a_wrong_password_is_presented_once_and_all_of_them_less_often_than_the_client_bears() {
    let holding = Shared::default();
    let given = answering(QBITTORRENT, &holding).await;
    let clients = clients();
    for password in ["one", "one", "two", "three", "four"] {
        let refused = clients.signed_in(&under(&given, password)).await.err();
        assert_eq!(refused.as_deref(), Some(REFUSED), "{password}");
    }
    let refused = clients.signed_in(&under(&given, "five")).await.err();
    assert_eq!(refused.as_deref(), Some(FULL));
    assert_eq!(within(&holding, |held| held.calls.len()), 4);
}

#[tokio::test]
async fn a_client_that_shuts_the_adapter_out_is_left_alone() {
    let clients = clients();
    for sent in [true, false] {
        let mut reached = false;
        let sending = async {
            reached = true;
            SHUT_OUT
        };
        let presented = clients
            .presenting(("a", "b"), sending, |status| judged(*status, false))
            .await;
        assert_eq!(presented, if sent { Ok(SHUT_OUT) } else { Err(SHUT) });
        assert_eq!(reached, sent);
    }
}

#[test]
fn what_the_client_answers_a_sign_in_says_whether_it_takes_the_account() {
    for (status, takes, says) in [
        (204, true, Judged::Taken),
        (200, false, Judged::Refused),
        (401, false, Judged::Refused),
        (SHUT_OUT, false, Judged::Shut),
        (500, false, Judged::Nothing),
    ] {
        assert_eq!(judged(status, takes), says, "{status}");
    }
}
