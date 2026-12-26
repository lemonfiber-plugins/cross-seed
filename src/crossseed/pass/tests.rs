use std::time::Duration;

use super::{Kept, Started, AWAITED, FILE};
use crate::crossseed::testing::Directory;

const STARTED: Started = Started {
    started: 1_800_000_000,
    dry_run: false,
    before: Some(1_799_000_000_000),
    ended: None,
};

#[test]
fn a_pass_ends_once_the_record_says_the_job_ran_since_it_started() {
    assert_eq!(
        STARTED
            .read_against(Some(1_800_000_000_000), 1_800_000_600)
            .ended,
        Some(1_800_000_600)
    );
}

#[test]
fn a_pass_runs_while_the_record_holds_what_it_held_as_it_started() {
    assert_eq!(STARTED.read_against(STARTED.before, 1_800_000_600), STARTED);
    assert_eq!(STARTED.read_against(None, 1_800_000_600), STARTED);
}

#[test]
fn a_pass_that_ended_keeps_when_it_was_first_read_to_have() {
    let ended = Started {
        ended: Some(1_800_000_100),
        ..STARTED
    };

    assert_eq!(
        ended.read_against(Some(1_800_000_900_000), 1_800_000_600),
        ended
    );
}

#[test]
fn a_pass_is_awaited_for_what_is_left_of_five_seconds_since_it_started() {
    assert_eq!(AWAITED, Duration::from_secs(5));
    assert_eq!(STARTED.awaited(STARTED.started), AWAITED);
    assert_eq!(STARTED.awaited(STARTED.started + 3), Duration::from_secs(2));
    assert_eq!(STARTED.awaited(STARTED.started + 5), Duration::ZERO);
    assert_eq!(STARTED.awaited(STARTED.started + 600), Duration::ZERO);
}

#[test]
fn a_pass_that_ended_or_started_after_now_is_not_awaited() {
    let ended = Started {
        ended: Some(STARTED.started),
        ..STARTED
    };

    assert_eq!(ended.awaited(STARTED.started), Duration::ZERO);
    assert_eq!(STARTED.awaited(STARTED.started - 1), Duration::ZERO);
}

#[tokio::test]
async fn a_pass_kept_is_read_back_and_none_is_read_where_none_was_kept() {
    let directory = Directory::new("pass-kept");
    let kept = Kept::in_directory(&directory.0);

    assert_eq!(kept.read().await, None);
    assert!(kept.write(STARTED).await.is_ok());
    assert_eq!(kept.read().await, Some(STARTED));
    assert_eq!(
        std::fs::metadata(directory.0.join(FILE))
            .map(|held| {
                use std::os::unix::fs::PermissionsExt as _;
                held.permissions().mode() & 0o777
            })
            .ok(),
        Some(0o600)
    );
}

#[tokio::test]
async fn a_pass_is_not_kept_where_the_directory_is_not_there() {
    let directory = Directory::new("pass-gone");
    let kept = Kept::in_directory(&directory.0.join("gone"));

    assert!(kept.write(STARTED).await.is_err());
}
