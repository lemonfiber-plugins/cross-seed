//! The files a torrent cross-seed cached describes, read from its metainfo.

use serde::Deserialize;

#[derive(Deserialize)]
struct Metainfo {
    info: Info,
}

#[derive(Deserialize)]
struct Info {
    name: String,
    #[serde(default)]
    files: Option<Vec<File>>,
}

#[derive(Deserialize)]
struct File {
    path: Vec<String>,
}

/// Each file `metainfo` describes, by its path within the torrent, under its folder where
/// it has one; none where it is not a torrent's metainfo.
#[must_use]
pub fn files(metainfo: &[u8]) -> Option<Vec<String>> {
    let info = serde_bencode::from_bytes::<Metainfo>(metainfo).ok()?.info;
    Some(match info.files {
        Some(files) => files
            .into_iter()
            .map(|file| format!("{}/{}", info.name, file.path.join("/")))
            .collect(),
        None => vec![info.name],
    })
}

/// `path` without its first component, which names a torrent's folder: what two torrents
/// describing the same files under folders named apart have in common.
#[must_use]
pub fn within(path: &str) -> &str {
    path.split_once('/').map_or(path, |(_, rest)| rest)
}

#[cfg(test)]
mod tests;
