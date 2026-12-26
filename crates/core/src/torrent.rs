//! A .torrent file's contents, as far as PandEH needs them: its info hash (BitTorrent
//! v1: the SHA-1 of the bencoded `info` dictionary), its name, and its files with their
//! sizes, and what checking its download takes (each piece's SHA-1). The tracker address
//! (with its personal key, for a private tracker's personalized torrent) is never read out.

use anyhow::{bail, Result};
use std::io::Read;
use std::path::Path;

/// One file in the torrent: its path below the torrent's folder ('/' separated; for a
/// single-file torrent, its name), and its size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub length: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// The v1 info hash, 40 lowercase hex digits.
    pub hash: String,
    /// The torrent's name: its folder's name, or (single file) the file's.
    pub name: String,
    /// One file, named `name`, rather than a folder of files.
    pub single: bool,
    pub files: Vec<File>,
    /// The bytes in each piece (the last may be shorter).
    pub piece_length: i64,
    /// Each piece's SHA-1, 20 bytes after 20 bytes.
    pub pieces: Vec<u8>,
    /// Padding files (BEP 47), which are only zeros between files: (the file they come
    /// before, `files.len()` at the end; their bytes).
    pub pads: Vec<(usize, i64)>,
}

impl Info {
    pub fn size(&self) -> i64 {
        self.files.iter().map(|f| f.length).sum()
    }
}

/// A bencoded value; strings as bytes.
#[derive(Debug)]
enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Dict(Vec<(Vec<u8>, Value)>),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(d) => d.iter().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v),
            _ => None,
        }
    }
    fn int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }
    fn text(&self) -> Option<String> {
        match self {
            Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }
    fn list(&self) -> &[Value] {
        match self {
            Value::List(l) => l,
            _ => &[],
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    depth: usize,
}

impl Reader<'_> {
    fn byte(&self) -> Result<u8> {
        match self.b.get(self.at) {
            Some(c) => Ok(*c),
            None => bail!("the torrent file ends early"),
        }
    }

    fn number_until(&mut self, end: u8) -> Result<i64> {
        let start = self.at;
        while self.byte()? != end {
            self.at += 1;
        }
        let text = std::str::from_utf8(&self.b[start..self.at])?;
        self.at += 1;
        Ok(text.parse()?)
    }

    fn value(&mut self) -> Result<Value> {
        self.depth += 1;
        if self.depth > 64 {
            bail!("the torrent file nests too deeply");
        }
        let v = match self.byte()? {
            b'i' => {
                self.at += 1;
                Value::Int(self.number_until(b'e')?)
            }
            b'l' => {
                self.at += 1;
                let mut l = Vec::new();
                while self.byte()? != b'e' {
                    l.push(self.value()?);
                }
                self.at += 1;
                Value::List(l)
            }
            b'd' => {
                self.at += 1;
                let mut d = Vec::new();
                while self.byte()? != b'e' {
                    let Value::Bytes(k) = self.value()? else {
                        bail!("a torrent dictionary key is not a string")
                    };
                    d.push((k, self.value()?));
                }
                self.at += 1;
                Value::Dict(d)
            }
            b'0'..=b'9' => {
                let n = self.number_until(b':')?;
                let n = usize::try_from(n)?;
                let end = self.at.checked_add(n).filter(|e| *e <= self.b.len());
                let Some(end) = end else {
                    bail!("the torrent file ends early")
                };
                let s = self.b[self.at..end].to_vec();
                self.at = end;
                Value::Bytes(s)
            }
            _ => bail!("not a torrent file"),
        };
        self.depth -= 1;
        Ok(v)
    }
}

/// A path element that would leave the torrent's folder, or name nothing.
fn safe(part: &str) -> bool {
    !part.is_empty() && part != "." && part != ".." && !part.contains(['/', '\\', ':'])
}

/// Read a .torrent file.
pub fn parse(bytes: &[u8]) -> Result<Info> {
    // The top-level dictionary, read key by key so the `info` value's own bytes are known.
    let mut r = Reader {
        b: bytes,
        at: 0,
        depth: 0,
    };
    if r.byte()? != b'd' {
        bail!("not a torrent file");
    }
    r.at += 1;
    let mut info: Option<(Value, &[u8])> = None;
    while r.byte()? != b'e' {
        let Value::Bytes(key) = r.value()? else {
            bail!("not a torrent file")
        };
        let start = r.at;
        let v = r.value()?;
        if key == b"info" {
            info = Some((v, &bytes[start..r.at]));
        }
    }
    let Some((info, raw)) = info else {
        bail!("the torrent file has no info part")
    };
    let hash = sha1_smol::Sha1::from(raw).digest().to_string();
    let name = info
        .get("name.utf-8")
        .or_else(|| info.get("name"))
        .and_then(Value::text)
        .unwrap_or_default();
    if !safe(&name) {
        bail!("the torrent's name is not a usable file name");
    }
    let mut files = Vec::new();
    let mut pads = Vec::new();
    let single = info.get("files").is_none();
    if single {
        let Some(length) = info.get("length").and_then(Value::int) else {
            bail!("the torrent lists no files (a BitTorrent v2-only torrent, which PandEH cannot read)")
        };
        files.push(File {
            path: name.clone(),
            length,
        });
    } else {
        for f in info.get("files").map(Value::list).unwrap_or_default() {
            // Padding files (BEP 47) are no files of the gallery's.
            if f.get("attr")
                .and_then(Value::text)
                .is_some_and(|a| a.contains('p'))
            {
                pads.push((
                    files.len(),
                    f.get("length").and_then(Value::int).unwrap_or(0),
                ));
                continue;
            }
            let parts: Vec<String> = f
                .get("path.utf-8")
                .or_else(|| f.get("path"))
                .map(Value::list)
                .unwrap_or_default()
                .iter()
                .filter_map(Value::text)
                .collect();
            if parts.is_empty() || !parts.iter().all(|p| safe(p)) {
                bail!("the torrent lists a file with an unusable path");
            }
            files.push(File {
                path: parts.join("/"),
                length: f.get("length").and_then(Value::int).unwrap_or(0),
            });
        }
    }
    let piece_length = info.get("piece length").and_then(Value::int).unwrap_or(0);
    let pieces = match info.get("pieces") {
        Some(Value::Bytes(b)) if b.len().is_multiple_of(20) && piece_length > 0 => b.clone(),
        _ => Vec::new(),
    };
    Ok(Info {
        hash,
        name,
        single,
        files,
        piece_length,
        pieces,
        pads,
    })
}

/// Whether the download at `top` (its folder; for a single-file torrent, the file) holds
/// what the torrent describes: every piece read back matches its SHA-1. Sizes alone do not
/// say a download is done: a client may make each file its full size at the start and fill
/// it in as pieces arrive. Reading stops at the first piece that does not match, so an
/// unfinished download costs little. Errors only for a torrent without pieces to check.
pub fn verify(
    top: &Path,
    single: bool,
    files: &[(String, i64)],
    piece_length: i64,
    pieces: &[u8],
    pads: &[(usize, i64)],
) -> Result<bool> {
    if piece_length <= 0 || pieces.is_empty() || !pieces.len().is_multiple_of(20) {
        bail!("the torrent has no pieces to check");
    }
    // The torrent's bytes in order: its files, and zeros for padding.
    let mut parts: Vec<(Option<std::path::PathBuf>, u64)> = Vec::new();
    for (i, (path, len)) in files.iter().enumerate() {
        for (_, n) in pads.iter().filter(|(at, _)| *at == i) {
            parts.push((None, (*n).max(0) as u64));
        }
        let p = if single {
            top.to_path_buf()
        } else {
            crate::scan::abs_path(top, path)
        };
        parts.push((Some(p), (*len).max(0) as u64));
    }
    for (_, n) in pads.iter().filter(|(at, _)| *at >= files.len()) {
        parts.push((None, (*n).max(0) as u64));
    }
    let piece = piece_length as u64;
    let mut hasher = sha1_smol::Sha1::new();
    let (mut in_piece, mut index) = (0u64, 0usize);
    let mut buf = vec![0u8; 256 * 1024];
    // The piece just read against its hash; on to the next.
    let mut matches = |hasher: &mut sha1_smol::Sha1| {
        let ok = pieces.get(index * 20..index * 20 + 20) == Some(&hasher.digest().bytes()[..]);
        hasher.reset();
        index += 1;
        ok
    };
    for (path, len) in parts {
        let mut reader: Box<dyn Read> = match &path {
            Some(p) => match std::fs::File::open(p) {
                Ok(f) => Box::new(f.take(len)),
                Err(_) => return Ok(false),
            },
            None => Box::new(std::io::repeat(0).take(len)),
        };
        let mut left = len;
        while left > 0 {
            let n = (buf.len() as u64).min(left).min(piece - in_piece) as usize;
            // A file shorter than the torrent says: not done.
            if reader.read_exact(&mut buf[..n]).is_err() {
                return Ok(false);
            }
            hasher.update(&buf[..n]);
            (in_piece, left) = (in_piece + n as u64, left - n as u64);
            if in_piece == piece {
                if !matches(&mut hasher) {
                    return Ok(false);
                }
                in_piece = 0;
            }
        }
    }
    if in_piece > 0 && !matches(&mut hasher) {
        return Ok(false);
    }
    Ok(index * 20 == pieces.len())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A bencoded byte string.
    pub fn s(t: &str) -> String {
        format!("{}:{t}", t.len())
    }

    /// An invented multi-file torrent, with a tracker address that must never be read out.
    pub fn sample() -> Vec<u8> {
        let files = format!(
            "l d{}i1000e{}l{}ee d{}i2500e{}l{}ee e",
            s("length"),
            s("path"),
            s("001.jpg"),
            s("length"),
            s("path"),
            s("002.png")
        )
        .replace(' ', "");
        let info = format!(
            "d{}{files}{}{}{}i16384e{}{}e",
            s("files"),
            s("name"),
            s("Invented Gallery"),
            s("piece length"),
            s("pieces"),
            s("01234567890123456789")
        );
        format!(
            "d{}{}{}{info}e",
            s("announce"),
            s("http://tracker.invalid/ABCDEFGHIJ/announce"),
            s("info")
        )
        .into_bytes()
    }

    #[test]
    fn reads_the_name_files_and_hash() {
        let t = sample();
        let i = parse(&t).unwrap();
        assert_eq!(i.name, "Invented Gallery");
        assert!(!i.single);
        assert_eq!(
            i.files,
            vec![
                File {
                    path: "001.jpg".into(),
                    length: 1000
                },
                File {
                    path: "002.png".into(),
                    length: 2500
                }
            ]
        );
        assert_eq!(i.size(), 3500);
        // The hash is of the info part's own bytes.
        let text = String::from_utf8(t.clone()).unwrap();
        let start = text.find("4:infod").unwrap() + 6;
        let info = &t[start..t.len() - 1];
        assert_eq!(i.hash, sha1_smol::Sha1::from(info).digest().to_string());
        assert_eq!(i.hash.len(), 40);
        // Not a torrent, or cut short: refused, never a panic.
        assert!(parse(b"<html>").is_err());
        assert!(parse(&t[..t.len() / 2]).is_err());
    }

    /// A torrent of these files (name, bytes) with pieces of `piece` bytes, and a padding
    /// file of `pad` zeros after the first.
    fn made(files: &[(&str, Vec<u8>)], piece: usize, pad: usize) -> Vec<u8> {
        let mut all = Vec::new();
        let mut list = String::from("l");
        for (i, (name, data)) in files.iter().enumerate() {
            all.extend_from_slice(data);
            list.push_str(&format!(
                "d{}i{}e{}l{}ee",
                s("length"),
                data.len(),
                s("path"),
                s(name)
            ));
            if i == 0 && pad > 0 {
                all.extend(std::iter::repeat_n(0u8, pad));
                list.push_str(&format!(
                    "d{}{}{}i{pad}e{}l{}{}ee",
                    s("attr"),
                    s("p"),
                    s("length"),
                    s("path"),
                    s(".pad"),
                    s(&pad.to_string())
                ));
            }
        }
        list.push('e');
        let mut hashes = Vec::new();
        for chunk in all.chunks(piece) {
            hashes.extend_from_slice(&sha1_smol::Sha1::from(chunk).digest().bytes());
        }
        let mut t = format!(
            "d{}d{}{list}{}{}{}i{piece}e6:pieces{}:",
            s("info"),
            s("files"),
            s("name"),
            s("Invented Gallery"),
            s("piece length"),
            hashes.len()
        )
        .into_bytes();
        t.extend_from_slice(&hashes);
        t.extend_from_slice(b"ee");
        t
    }

    #[test]
    fn a_download_is_done_when_every_piece_matches() {
        let one: Vec<u8> = (0..70_000u32).map(|i| (i * 7) as u8).collect();
        let two: Vec<u8> = (0..33_333u32).map(|i| (i * 13 + 1) as u8).collect();
        let t = made(
            &[("001.jpg", one.clone()), ("002.jpg", two.clone())],
            16_384,
            1_000,
        );
        let i = parse(&t).unwrap();
        assert_eq!(i.files.len(), 2);
        assert_eq!(i.pads, vec![(1, 1_000)]);
        assert_eq!(i.piece_length, 16_384);
        let files: Vec<(String, i64)> =
            i.files.iter().map(|f| (f.path.clone(), f.length)).collect();
        let check =
            |dir: &Path| verify(dir, false, &files, i.piece_length, &i.pieces, &i.pads).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let top = tmp.path().join("Invented Gallery");
        std::fs::create_dir_all(&top).unwrap();
        std::fs::write(top.join("001.jpg"), &one).unwrap();
        std::fs::write(top.join("002.jpg"), &two).unwrap();
        assert!(check(&top));
        // Full size from the start, filled in as pieces come: not done while any is missing.
        let mut part = two.clone();
        part[20_000..30_000].fill(0);
        std::fs::write(top.join("002.jpg"), &part).unwrap();
        assert!(!check(&top));
        // A file missing or short.
        std::fs::write(top.join("002.jpg"), &two[..100]).unwrap();
        assert!(!check(&top));
        std::fs::remove_file(top.join("002.jpg")).unwrap();
        assert!(!check(&top));
        // No pieces to go by: said so, not taken as done.
        assert!(verify(&top, false, &files, 0, &[], &[]).is_err());
    }

    #[test]
    fn a_single_file_and_unsafe_paths() {
        let info = format!(
            "d{}i777e{}{}e",
            s("length"),
            s("name"),
            s("Invented Gallery.cbz")
        );
        let t = format!("d{}{info}e", s("info"));
        let i = parse(t.as_bytes()).unwrap();
        assert!(i.single);
        assert_eq!(
            i.files,
            vec![File {
                path: "Invented Gallery.cbz".into(),
                length: 777
            }]
        );
        let bad = format!(
            "d{}d{}l d{}i1e{}l{}{}ee e{}{}ee",
            s("info"),
            s("files"),
            s("length"),
            s("path"),
            s(".."),
            s("x"),
            s("name"),
            s("X")
        )
        .replace(' ', "");
        assert!(parse(bad.as_bytes()).is_err());
    }
}
