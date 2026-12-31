//! The files a torrent cross-seed cached describes, read from its metainfo, and how they
//! compare with the files the local item holds, by size as cross-seed compares them; and the
//! metainfo of a torrent made of one file.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use aws_lc_rs::digest::{digest, SHA1_FOR_LEGACY_USE_ONLY};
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
    #[serde(default)]
    announce: Option<String>,
    #[serde(default, rename = "announce-list")]
    announce_list: Vec<Vec<String>>,
}

/// A torrent as its metainfo describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// Its info hash.
    pub info_hash: String,
    /// Each file, under its folder where it has one.
    pub files: Vec<File>,
    /// The host of each tracker it names.
    pub hosts: BTreeSet<String>,
}

/// The host of the tracker at `address`, or `address` itself where it is a host already.
#[must_use]
pub fn host(address: &str) -> Option<String> {
    let named = |url: &str| reqwest::Url::parse(url).ok()?.host_str().map(str::to_owned);
    let address = address.trim();
    named(address).or_else(|| {
        (!address.contains(['*', ' ', '/']))
            .then(|| named(&format!("http://{address}")))
            .flatten()
    })
}

/// The most lists and dictionaries within one another a torrent's metainfo is read through.
const DEEPEST: usize = 32;

/// Where the bencoded value that begins at `at` in `bytes` ends.
fn ends(bytes: &[u8], at: usize, deep: usize) -> Option<usize> {
    let first = *bytes.get(at)?;
    let until = |mark: u8| {
        let rest = bytes.get(at..)?;
        rest.iter()
            .position(|byte| *byte == mark)
            .map(|far| at + far)
    };
    match first {
        b'i' => until(b'e').map(|end| end + 1),
        b'l' | b'd' if deep < DEEPEST => {
            let mut at = at + 1;
            while *bytes.get(at)? != b'e' {
                at = ends(bytes, at, deep + 1)?;
            }
            Some(at + 1)
        }
        b'0'..=b'9' => {
            let colon = until(b':')?;
            let length: usize = std::str::from_utf8(bytes.get(at..colon)?)
                .ok()?
                .parse()
                .ok()?;
            let end = colon.checked_add(1)?.checked_add(length)?;
            (end <= bytes.len()).then_some(end)
        }
        _ => None,
    }
}

/// The bytes of `metainfo` that its info is, which its info hash is made of.
fn info_of(metainfo: &[u8]) -> Option<&[u8]> {
    let mut at = metainfo.strip_prefix(b"d").map(|_| 1)?;
    while *metainfo.get(at)? != b'e' {
        let value = ends(metainfo, at, 0)?;
        let after = ends(metainfo, value, 0)?;
        if metainfo.get(at..value)? == b"4:info" {
            return metainfo.get(value..after);
        }
        at = after;
    }
    None
}

/// The torrent `metainfo` describes; none where it is not a torrent's metainfo.
#[must_use]
pub fn described(metainfo: &[u8]) -> Option<Described> {
    let read = serde_bencode::from_bytes::<Metainfo>(metainfo).ok()?;
    let info_hash = hexed(digest(&SHA1_FOR_LEGACY_USE_ONLY, info_of(metainfo)?).as_ref());
    let named = read
        .announce
        .iter()
        .chain(read.announce_list.iter().flatten());
    Some(Described {
        info_hash,
        files: files(metainfo)?,
        hosts: named.filter_map(|address| host(address)).collect(),
    })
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

/// How metainfo that holds nothing before its info begins.
const INFO_FIRST: &[u8] = b"d4:info";

/// The length of a piece, in bytes: the shortest a torrent may have.
pub const PIECE: usize = 16 * 1024;

/// The metainfo of a private torrent of one file named `name` holding `contents`, at most
/// [`PIECE`] long, naming no tracker, and its info hash. `source` sets it apart from another
/// torrent of the same file.
#[must_use]
pub fn made(name: &str, contents: &[u8], source: &str) -> (Vec<u8>, String) {
    let hashed = |bytes: &[u8]| digest(&SHA1_FOR_LEGACY_USE_ONLY, bytes);
    let pieces = hashed(contents);
    let mut info = format!(
        "d6:lengthi{}e4:name{}:{name}12:piece lengthi{PIECE}e6:pieces{}:",
        contents.len(),
        name.len(),
        pieces.as_ref().len(),
    )
    .into_bytes();
    info.extend(pieces.as_ref());
    info.extend(format!("7:privatei1e6:source{}:{source}e", source.len()).into_bytes());
    let named = hexed(hashed(&info).as_ref());
    let mut metainfo = INFO_FIRST.to_vec();
    metainfo.extend(info);
    metainfo.push(b'e');
    (metainfo, named)
}

/// `bytes` in lowercase hexadecimal.
#[must_use]
pub fn hexed(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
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
