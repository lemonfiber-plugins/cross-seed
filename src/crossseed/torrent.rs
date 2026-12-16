//! The files a torrent cross-seed cached describes, read from its metainfo, and how they
//! compare with the files the local item holds, by size as cross-seed compares them.

use serde::Deserialize;

/// One file, by its path within its torrent and its length in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct File {
    /// Its path, under its torrent's folder where it has one.
    pub path: String,
    /// Its length in bytes.
    pub length: u64,
}

impl File {
    /// Its name, the last part of its path.
    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

#[derive(Deserialize)]
struct Metainfo {
    info: Info,
}

#[derive(Deserialize)]
struct Info {
    name: String,
    #[serde(default)]
    length: u64,
    #[serde(default)]
    files: Option<Vec<Part>>,
}

#[derive(Deserialize)]
struct Part {
    length: u64,
    path: Vec<String>,
}

/// Each file `metainfo` describes, under its folder where it has one; none where it is
/// not a torrent's metainfo.
#[must_use]
pub fn files(metainfo: &[u8]) -> Option<Vec<File>> {
    let info = serde_bencode::from_bytes::<Metainfo>(metainfo).ok()?.info;
    Some(match info.files {
        Some(parts) => parts
            .into_iter()
            .map(|part| File {
                path: format!("{}/{}", info.name, part.path.join("/")),
                length: part.length,
            })
            .collect(),
        None => vec![File {
            path: info.name,
            length: info.length,
        }],
    })
}

/// How the files a torrent describes compare with those an item holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compared {
    /// Whether the item holds any of them.
    pub holds_any: bool,
    /// The path of each the item does not hold.
    pub missing: Vec<String>,
}

/// How `described` compares with `held`: each described file is held by a held file of its
/// length, by one of its name too where several have that length, each held file holding
/// one described file at most, as cross-seed matches a partial.
#[must_use]
pub fn compared(described: &[File], held: &[File]) -> Compared {
    let mut available: Vec<&File> = held.iter().collect();
    let mut missing = Vec::new();
    let mut holds_any = false;
    for file in described {
        let sized: Vec<usize> = (0..available.len())
            .filter(|&at| {
                available
                    .get(at)
                    .is_some_and(|one| one.length == file.length)
            })
            .collect();
        let found = if sized.len() > 1 {
            sized.into_iter().find(|&at| {
                available
                    .get(at)
                    .is_some_and(|one| one.name() == file.name())
            })
        } else {
            sized.first().copied()
        };
        match found {
            Some(at) => {
                available.remove(at);
                holds_any = true;
            }
            None => missing.push(file.path.clone()),
        }
    }
    Compared { holds_any, missing }
}

#[cfg(test)]
mod tests;
