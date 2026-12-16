use super::{Decided, Held, Indexer, Record, Unread, MOST};
use crate::crossseed::testing::{seeded, Directory};
use crate::crossseed::torrent::File;

/// When the pinned cross-seed recorded its search job last ran, in the record it wrote.
const SEARCHED: i64 = 1_797_185_627_118;

#[test]
fn the_record_the_pinned_cross_seed_wrote_is_read_with_what_its_log_holds() {
    let (directory, _written) = Directory::running("record-log");
    let record = Record::in_directory(&directory.0);

    assert_eq!(record.last_run("search").ok(), Some(Some(SEARCHED)));
    assert_eq!(record.last_run("inject").ok(), Some(None));
    assert_eq!(
        record.indexers().ok(),
        Some(vec![Indexer {
            name: "http://127.0.0.1:9/api".to_owned(),
            url: "http://127.0.0.1:9/api".to_owned(),
            key: "probe".to_owned(),
            status: None,
        }])
    );
}

#[test]
fn reading_the_record_writes_nothing_to_it() {
    let (directory, _written) = Directory::running("record-untouched");
    let before = std::fs::read(directory.0.join("cross-seed.db-wal")).ok();
    let record = Record::in_directory(&directory.0);

    assert!(record.indexers().is_ok());
    assert!(record.decided_since(0).is_ok());
    assert_eq!(
        std::fs::read(directory.0.join("cross-seed.db-wal")).ok(),
        before
    );
}

#[test]
fn what_cross_seed_goes_on_to_write_is_read_while_it_runs() {
    let (directory, written) = Directory::running("record-goes-on");
    seeded(
        written.as_ref(),
        "UPDATE job_log SET last_run = 1800000000000 WHERE name = 'search';
         INSERT INTO indexer (url, apikey, active, status, name) VALUES
           ('http://tracker.example/api', 'k', 1, 'RATE_LIMITED', 'Tracker'),
           ('http://off.example/api', 'k', 0, NULL, 'Off');
         INSERT INTO searchee (id, name) VALUES (1, 'Film.2024'), (2, 'Show.S01');
         INSERT INTO decision (searchee_id, guid, info_hash, decision, first_seen, last_seen) VALUES
           (1, 'https://tracker.example/dl/1', 'aa', 'MATCH', 1800000000000, 1800000000500),
           (2, 'https://tracker.example/dl/2', NULL, 'SIZE_MISMATCH', 1700000000000, 1700000000000),
           (2, 'https://other.example/dl/3', 'bb', 'MATCH_PARTIAL', 1800000000000, 1800000000900);
         INSERT INTO client_searchee (client_host, info_hash, name, files, save_path) VALUES
           ('qbittorrent', 'cc', 'Film.2024', '[{\"name\":\"Film.mkv\",\"path\":\"Film.2024/Film.mkv\",\"length\":1}]', '/data/downloads/complete/movies'),
           ('qbittorrent', 'dd', 'Broken', 'not json', '/data/downloads/complete/tv');",
    );
    let record = Record::in_directory(&directory.0);

    assert_eq!(
        record.last_run("search").ok(),
        Some(Some(1_800_000_000_000))
    );
    assert_eq!(
        record.indexers().ok().map(|indexers| indexers
            .into_iter()
            .map(|indexer| (indexer.name, indexer.status))
            .collect::<Vec<_>>()),
        Some(vec![
            ("http://127.0.0.1:9/api".to_owned(), None),
            ("Tracker".to_owned(), Some("RATE_LIMITED".to_owned())),
        ])
    );
    assert_eq!(
        record.decided_since(1_800_000_000_000).ok(),
        Some(vec![
            Decided {
                item: "Show.S01".to_owned(),
                guid: "https://other.example/dl/3".to_owned(),
                info_hash: Some("bb".to_owned()),
                decision: "MATCH_PARTIAL".to_owned(),
            },
            Decided {
                item: "Film.2024".to_owned(),
                guid: "https://tracker.example/dl/1".to_owned(),
                info_hash: Some("aa".to_owned()),
                decision: "MATCH".to_owned(),
            },
        ])
    );
    assert_eq!(
        record.held("Film.2024").ok(),
        Some(Some(Held {
            name: "Film.2024".to_owned(),
            save_path: "/data/downloads/complete/movies".to_owned(),
            files: vec![File {
                path: "Film.2024/Film.mkv".to_owned(),
                length: 1,
            }],
        }))
    );
    assert_eq!(
        record.held("Broken").ok().flatten().map(|held| held.files),
        Some(Vec::new())
    );
    assert_eq!(record.held("Nothing").ok(), Some(None));
    assert_eq!(
        record.save_paths().ok(),
        Some(vec![
            "/data/downloads/complete/movies".to_owned(),
            "/data/downloads/complete/tv".to_owned(),
        ])
    );
}

#[test]
fn no_more_decisions_are_read_than_the_most() {
    let (directory, written) = Directory::running("record-most");
    seeded(
        written.as_ref(),
        "INSERT INTO searchee (id, name) VALUES (1, 'Film');",
    );
    for at in 0..=MOST {
        seeded(
            written.as_ref(),
            &format!(
                "INSERT INTO decision (searchee_id, guid, decision, last_seen) VALUES (1, 'g{at}', 'MATCH', {at});"
            ),
        );
    }

    assert_eq!(
        Record::in_directory(&directory.0)
            .decided_since(0)
            .ok()
            .map(|decided| decided.len()),
        usize::try_from(MOST).ok()
    );
}

#[test]
fn a_record_that_is_not_there_is_a_cross_seed_that_is_not_running() {
    let directory = Directory::new("record-missing");
    let record = Record::in_directory(&directory.0);

    assert!(matches!(record.last_run("search"), Err(Unread::Closed)));
    assert!(matches!(record.indexers(), Err(Unread::Closed)));
    assert!(matches!(record.decided_since(0), Err(Unread::Closed)));
    assert!(matches!(record.held("Film"), Err(Unread::Closed)));
    assert!(matches!(record.save_paths(), Err(Unread::Closed)));
}

#[test]
fn a_row_holding_what_cross_seed_never_writes_cannot_be_read() {
    let (directory, written) = Directory::running("record-unlike");
    seeded(
        written.as_ref(),
        "INSERT INTO indexer (url, apikey, active, status, name) VALUES
           (X'00', 'k', 1, 'OK', X'00');
         INSERT INTO searchee (id, name) VALUES (1, X'00');
         INSERT INTO decision (searchee_id, guid, info_hash, decision, first_seen, last_seen) VALUES
           (1, X'00', 'aa', 'MATCH', 1, 1);
         INSERT INTO client_searchee (client_host, info_hash, name, files, save_path) VALUES
           ('qbittorrent', 'cc', 'Film', '[]', X'00');",
    );
    let record = Record::in_directory(&directory.0);

    assert!(matches!(record.indexers(), Err(Unread::Failed(_))));
    assert!(matches!(record.decided_since(0), Err(Unread::Failed(_))));
    assert!(matches!(record.held("Film"), Err(Unread::Failed(_))));
    assert!(matches!(record.save_paths(), Err(Unread::Failed(_))));
}

#[test]
fn a_record_that_holds_no_table_cross_seed_keeps_cannot_be_read() {
    let directory = Directory::new("record-empty");
    let made = rusqlite::Connection::open(directory.0.join(super::FILE))
        .and_then(|made| made.execute_batch("CREATE TABLE other (id integer);"));
    assert!(made.is_ok());
    let record = Record::in_directory(&directory.0);

    assert!(matches!(record.last_run("search"), Err(Unread::Failed(_))));
    assert!(matches!(record.indexers(), Err(Unread::Failed(_))));
    assert!(matches!(record.decided_since(0), Err(Unread::Failed(_))));
    assert!(matches!(record.held("Film"), Err(Unread::Failed(_))));
    assert!(matches!(record.save_paths(), Err(Unread::Failed(_))));
}

#[test]
fn a_file_that_is_not_a_database_is_a_cross_seed_that_is_not_running() {
    let directory = Directory::new("record-garbage");
    assert!(std::fs::write(directory.0.join(super::FILE), b"not a database").is_ok());

    assert!(matches!(
        Record::in_directory(&directory.0).indexers(),
        Err(Unread::Closed)
    ));
}
