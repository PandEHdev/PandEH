//! PandEH core: index database, scanning and caches. No UI dependency.

pub mod chain;
pub mod chapters;
pub mod collections;
pub mod db;
pub mod decode;
pub mod doubles;
pub mod dupes;
pub mod export;
pub mod filehash;
pub mod fingerprint;
pub mod formats;
pub mod groups;
pub mod history;
pub mod inbox;
pub mod internal;
pub mod io;
pub mod log;
pub mod lookup_stats;
pub mod meta;
pub mod natsort;
pub mod order;
pub mod pack;
pub mod pagecache;
pub mod pages;
pub mod paths;
pub mod platform;
pub mod problems;
pub mod query;
pub mod rename;
pub mod scan;
pub mod search;
pub mod stats;
pub mod status;
pub mod styles;
pub mod tags;
pub mod thumbs;
pub mod torrent;
pub mod trash;
pub mod upscale;
pub mod versions;
#[cfg(windows)]
pub mod wic;

pub use rusqlite;

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
