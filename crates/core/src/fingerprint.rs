//! Gallery identity: a hash of the sorted page file names and sizes.
//!
//! Only the base name of each page is hashed, so a folder and the archive
//! packed from it (even with a wrapping top-level directory) share an identity.

/// `pages` is (file name or archive entry path, size in bytes).
pub fn fingerprint<'a>(pages: impl Iterator<Item = (&'a str, i64)>) -> String {
    let mut items: Vec<(&str, i64)> = pages
        .map(|(n, s)| (n.rsplit(['/', '\\']).next().unwrap_or(n), s))
        .collect();
    items.sort_unstable();
    let mut h = blake3::Hasher::new();
    for (name, size) in items {
        h.update(name.as_bytes());
        h.update(&[0]);
        h.update(&size.to_le_bytes());
    }
    let hex = h.finalize().to_hex();
    hex.as_str()[..32].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_independent_and_basename_only() {
        let a = fingerprint([("2.jpg", 20), ("1.jpg", 10)].into_iter());
        let b = fingerprint([("Title/1.jpg", 10), ("Title/2.jpg", 20)].into_iter());
        let c = fingerprint([("1.jpg", 10), ("2.jpg", 21)].into_iter());
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 32);
    }
}
