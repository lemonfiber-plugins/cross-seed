use super::{compared, files, made, Compared, File};

fn file(path: &str, length: u64) -> File {
    File {
        path: path.to_owned(),
        length,
    }
}

#[test]
fn a_torrent_of_many_files_names_each_under_its_folder_with_its_length() {
    let metainfo = b"d4:infod5:filesld6:lengthi1e4:pathl8:Film.mkveed6:lengthi2e4:pathl4:Subs6:en.srteee4:name4:Film12:piece lengthi16384e6:pieces0:ee";

    assert_eq!(
        files(metainfo),
        Some(vec![file("Film/Film.mkv", 1), file("Film/Subs/en.srt", 2)])
    );
}

#[test]
fn a_torrent_of_one_file_names_it_alone() {
    let metainfo = b"d4:infod6:lengthi7e4:name8:Film.mkv12:piece lengthi16384e6:pieces0:ee";

    assert_eq!(files(metainfo), Some(vec![file("Film.mkv", 7)]));
}

#[test]
fn what_is_not_a_torrent_names_nothing() {
    for other in [
        b"not bencode".as_slice(),
        b"d3:foo3:bare",
        b"d4:infoxe",
        b"d4:info",
    ] {
        assert_eq!(files(other), None, "{}", String::from_utf8_lossy(other));
    }
}

#[test]
fn a_file_is_held_by_one_of_its_length_whatever_its_folder_or_name() {
    let held = [file("Film.2024/Film.mkv", 10), file("Film.2024/x.nfo", 3)];

    assert_eq!(
        compared(
            &[
                file("Film.Copy/Renamed.mkv", 10),
                file("Film.Copy/en.srt", 2)
            ],
            &held
        ),
        Compared {
            holds_any: true,
            missing: vec!["Film.Copy/en.srt".to_owned()],
        }
    );
}

#[test]
fn among_several_of_its_length_a_file_is_held_only_by_one_of_its_name_and_each_once() {
    let held = [file("A/one.mkv", 5), file("A/two.mkv", 5)];

    assert_eq!(
        compared(&[file("B/three.mkv", 5)], &held),
        Compared {
            holds_any: false,
            missing: vec!["B/three.mkv".to_owned()],
        }
    );
    assert_eq!(
        compared(&[file("B/two.mkv", 5), file("B/three.mkv", 5)], &held),
        Compared {
            holds_any: true,
            missing: Vec::new(),
        }
    );
    assert_eq!(
        compared(
            &[file("B/one.mkv", 5), file("B/one.mkv", 5)],
            &[file("A/one.mkv", 5)]
        ),
        Compared {
            holds_any: true,
            missing: vec!["B/one.mkv".to_owned()],
        }
    );
}

#[test]
fn an_item_holding_none_of_the_files_holds_nothing_and_misses_each() {
    assert_eq!(
        compared(&[file("B/one.mkv", 5)], &[file("A/one.mkv", 6)]),
        Compared {
            holds_any: false,
            missing: vec!["B/one.mkv".to_owned()],
        }
    );
}

#[test]
fn a_torrent_made_of_a_file_is_private_names_no_tracker_and_hashes_as_its_client_hashes_it() {
    let (metainfo, info_hash) = made("a.txt", b"held", "one");
    let (_, other) = made("a.txt", b"held", "two");

    assert_eq!(files(&metainfo), Some(vec![file("a.txt", 4)]));
    let text = String::from_utf8_lossy(&metainfo);
    assert!(text.contains("7:privatei1e") && !text.contains("announce"));
    assert_eq!(info_hash, "e6bb3e66f79f184bf2919d69c0b62dcabf0e7cf6");
    assert_ne!(info_hash, other);
}
