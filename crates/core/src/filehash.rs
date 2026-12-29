//! SHA-1 fingerprints of page files. E-Hentai identifies every image by its
//! file's SHA-1, so a page that is byte-for-byte the site's original (as its
//! archives deliver them) has the same fingerprint there, whatever the gallery
//! is called. The lookup searches by the first page's: it is the cover there.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

/// Lowercase hex SHA-1 of some bytes.
pub fn sha1_hex(bytes: &[u8]) -> String {
    sha1_smol::Sha1::from(bytes).digest().to_string()
}

/// Lowercase hex SHA-256 of some bytes: what a program downloaded is checked by.
pub fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The fingerprint of a gallery's first page, read from its file as stored.
/// None when it has no pages or its folder or archive cannot be read right now.
pub fn cover_sha1(conn: &Connection, gallery_id: i64) -> Result<Option<String>> {
    let found: Option<(String, String, i64)> = conn
        .query_row(
            &format!("SELECT {}, g.path, g.kind FROM galleries g JOIN roots r ON r.id=g.root_id WHERE g.id=?1", crate::db::ROOT_PATH),
            [gallery_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((root, rel, kind)) = found else {
        return Ok(None);
    };
    let pages = crate::query::pages(conn, gallery_id)?;
    let Some(first) = pages.first() else {
        return Ok(None);
    };
    let src = crate::io::PageSource::new(Path::new(&root), &rel, kind, &first.filename);
    Ok(crate::io::read_page(&src)
        .ok()
        .map(|bytes| sha1_hex(&bytes)))
}

/// Every page's file name and fingerprint, in reading order (None for a page that
/// could not be read). None when the gallery's folder or archive cannot be reached.
pub fn page_sha1s(
    conn: &Connection,
    gallery_id: i64,
) -> Result<Option<Vec<(String, Option<String>)>>> {
    let found: Option<(String, String, i64)> = conn
        .query_row(
            &format!("SELECT {}, g.path, g.kind FROM galleries g JOIN roots r ON r.id=g.root_id WHERE g.id=?1", crate::db::ROOT_PATH),
            [gallery_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((root, rel, kind)) = found else {
        return Ok(None);
    };
    let pages = crate::query::pages(conn, gallery_id)?;
    let mut out = Vec::with_capacity(pages.len());
    let mut any = false;
    for p in pages {
        let src = crate::io::PageSource::new(Path::new(&root), &rel, kind, &p.filename);
        let sha = crate::io::read_page(&src).ok().map(|b| sha1_hex(&b));
        any |= sha.is_some();
        out.push((p.filename, sha));
    }
    Ok((any || out.is_empty()).then_some(out))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sha1_matches_the_standard() {
        assert_eq!(
            super::sha1_hex(b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            super::sha1_hex(b""),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
    }
}
