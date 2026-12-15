use super::{files, within};

#[test]
fn a_torrent_of_many_files_names_each_under_its_folder() {
    let metainfo = b"d4:infod5:filesld6:lengthi1e4:pathl8:Film.mkveed6:lengthi2e4:pathl4:Subs6:en.srteee4:name4:Film12:piece lengthi16384e6:pieces0:ee";

    assert_eq!(
        files(metainfo),
        Some(vec![
            "Film/Film.mkv".to_owned(),
            "Film/Subs/en.srt".to_owned()
        ])
    );
}

#[test]
fn a_torrent_of_one_file_names_it_alone() {
    let metainfo = b"d4:infod6:lengthi1e4:name8:Film.mkv12:piece lengthi16384e6:pieces0:ee";

    assert_eq!(files(metainfo), Some(vec!["Film.mkv".to_owned()]));
}

#[test]
fn what_is_not_a_torrent_names_nothing() {
    assert_eq!(files(b"not bencode"), None);
}

#[test]
fn a_path_within_its_folder_drops_the_folder_and_a_lone_file_keeps_its_name() {
    assert_eq!(within("Film/Subs/en.srt"), "Subs/en.srt");
    assert_eq!(within("Film.mkv"), "Film.mkv");
}
