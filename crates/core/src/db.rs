//! SQLite index database: connection setup, migrations and root management.

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

/// Each entry migrates from version `index` to `index + 1`.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE roots(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  path TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT 'library',
  last_scan_at INTEGER
);
-- Every directory seen by the scanner; drives the unchanged-folder skip.
CREATE TABLE dirs(
  root_id INTEGER NOT NULL,
  path TEXT NOT NULL,
  mtime INTEGER NOT NULL,
  subdirs INTEGER NOT NULL,
  PRIMARY KEY(root_id, path)
) WITHOUT ROWID;
CREATE TABLE galleries(
  id INTEGER PRIMARY KEY,
  root_id INTEGER NOT NULL REFERENCES roots(id),
  path TEXT NOT NULL,              -- relative to the root, '/' separated
  kind INTEGER NOT NULL DEFAULT 0, -- 0 folder, 1 archive
  folder_name TEXT NOT NULL,
  display_title TEXT NOT NULL,
  fingerprint TEXT NOT NULL,
  page_count INTEGER NOT NULL,
  cover_page INTEGER NOT NULL DEFAULT 0,
  size_bytes INTEGER NOT NULL,
  mtime INTEGER NOT NULL,
  added_at INTEGER NOT NULL,
  last_read_at INTEGER,
  last_page INTEGER NOT NULL DEFAULT 0,
  read_count INTEGER NOT NULL DEFAULT 0,
  finished INTEGER NOT NULL DEFAULT 0,
  favorite INTEGER NOT NULL DEFAULT 0,
  rating INTEGER NOT NULL DEFAULT 0,
  source_url TEXT,
  missing INTEGER NOT NULL DEFAULT 0,
  UNIQUE(root_id, path)
);
CREATE INDEX galleries_fingerprint ON galleries(fingerprint);
CREATE INDEX galleries_added ON galleries(added_at, id);
CREATE INDEX galleries_title ON galleries(display_title COLLATE NOCASE, id);
CREATE INDEX galleries_last_read ON galleries(last_read_at, id);
CREATE INDEX galleries_pages ON galleries(page_count, id);
CREATE INDEX galleries_rating ON galleries(rating, id);
CREATE INDEX galleries_size ON galleries(size_bytes, id);
CREATE TABLE pages(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL,
  filename TEXT NOT NULL,
  width INTEGER,
  height INTEGER,
  size_bytes INTEGER NOT NULL,
  mtime INTEGER NOT NULL,
  PRIMARY KEY(gallery_id, idx)
) WITHOUT ROWID;
CREATE TABLE tags(
  id INTEGER PRIMARY KEY,
  namespace TEXT NOT NULL DEFAULT '',
  name TEXT NOT NULL,
  UNIQUE(namespace, name)
);
CREATE TABLE gallery_tags(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  source INTEGER NOT NULL DEFAULT 1, -- 0 imported, 1 user
  PRIMARY KEY(gallery_id, tag_id)
) WITHOUT ROWID;
CREATE INDEX gallery_tags_tag ON gallery_tags(tag_id, gallery_id);
CREATE TABLE collections(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL
);
CREATE TABLE collection_items(
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  PRIMARY KEY(collection_id, gallery_id)
) WITHOUT ROWID;
CREATE INDEX collection_items_pos ON collection_items(collection_id, position);
CREATE TABLE saved_searches(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  query TEXT NOT NULL,
  position INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE VIRTUAL TABLE galleries_fts USING fts5(
  display_title, folder_name,
  content='galleries', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER galleries_fts_ai AFTER INSERT ON galleries BEGIN
  INSERT INTO galleries_fts(rowid, display_title, folder_name)
  VALUES (new.id, new.display_title, new.folder_name);
END;
CREATE TRIGGER galleries_fts_ad AFTER DELETE ON galleries BEGIN
  INSERT INTO galleries_fts(galleries_fts, rowid, display_title, folder_name)
  VALUES ('delete', old.id, old.display_title, old.folder_name);
END;
CREATE TRIGGER galleries_fts_au AFTER UPDATE OF display_title, folder_name ON galleries BEGIN
  INSERT INTO galleries_fts(galleries_fts, rowid, display_title, folder_name)
  VALUES ('delete', old.id, old.display_title, old.folder_name);
  INSERT INTO galleries_fts(rowid, display_title, folder_name)
  VALUES (new.id, new.display_title, new.folder_name);
END;
"#,
    r#"
-- Per-tag gallery counts for autocomplete, kept current by triggers.
ALTER TABLE tags ADD COLUMN count INTEGER NOT NULL DEFAULT 0;
CREATE INDEX tags_name ON tags(name);
CREATE TRIGGER gallery_tags_ai AFTER INSERT ON gallery_tags BEGIN
  UPDATE tags SET count=count+1 WHERE id=new.tag_id;
END;
CREATE TRIGGER gallery_tags_ad AFTER DELETE ON gallery_tags BEGIN
  UPDATE tags SET count=count-1 WHERE id=old.tag_id;
END;
UPDATE tags SET count=(SELECT COUNT(*) FROM gallery_tags WHERE tag_id=tags.id);
"#,
    r#"
-- 0: title derived from the folder name or a sidecar; 1: edited by the user.
ALTER TABLE galleries ADD COLUMN title_source INTEGER NOT NULL DEFAULT 0;
-- Pages viewed per gallery per day (days since the Unix epoch).
CREATE TABLE read_log(
  day INTEGER NOT NULL,
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  pages INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(day, gallery_id)
) WITHOUT ROWID;
"#,
    r#"
-- Files that need attention: wrong_extension, damaged, unreadable.
CREATE TABLE problems(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  page INTEGER NOT NULL,
  kind TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  PRIMARY KEY(gallery_id, page, kind)
) WITHOUT ROWID;
-- Galleries marked for deletion, waiting for review.
CREATE TABLE delete_queue(
  gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE,
  added_at INTEGER NOT NULL
);
-- Perceptual hash of each cover, for near-duplicate detection.
CREATE TABLE cover_hashes(
  gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE,
  hash INTEGER NOT NULL,
  key TEXT NOT NULL
);
-- Pairs the user said are not duplicates (a < b).
CREATE TABLE dupe_ignored(a INTEGER NOT NULL, b INTEGER NOT NULL, PRIMARY KEY(a, b)) WITHOUT ROWID;
-- Where a root lives on each machine (portable mode).
CREATE TABLE root_locations(
  root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
  machine TEXT NOT NULL,
  path TEXT NOT NULL,
  PRIMARY KEY(root_id, machine)
) WITHOUT ROWID;
"#,
    r#"
-- Online metadata lookup: one persisted, resumable queue per site.
-- state: pending, identified (candidates found), review, done, none (no match), failed.
CREATE TABLE lookup_queue(
  gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE,
  site TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending',
  remote TEXT NOT NULL DEFAULT '',
  confidence REAL NOT NULL DEFAULT 0,
  attempts INTEGER NOT NULL DEFAULT 0,
  detail TEXT NOT NULL DEFAULT '',
  queued_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX lookup_queue_state ON lookup_queue(site, state, queued_at);
-- Pacing state per site: survives restarts, so limits cannot be dodged by relaunching.
CREATE TABLE lookup_sites(
  site TEXT PRIMARY KEY,
  halted TEXT,
  day INTEGER NOT NULL DEFAULT 0,
  used_today INTEGER NOT NULL DEFAULT 0,
  next_at INTEGER NOT NULL DEFAULT 0,
  backoff_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
"#,
    r#"
-- Tag highlighting: named sets of per-tag colour, weight (0-100) and hidden flag.
CREATE TABLE tagsets(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  enabled INTEGER NOT NULL DEFAULT 1,
  color TEXT NOT NULL DEFAULT ''
);
CREATE TABLE tag_styles(
  tagset_id INTEGER NOT NULL REFERENCES tagsets(id) ON DELETE CASCADE,
  tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  color TEXT NOT NULL DEFAULT '',
  weight INTEGER NOT NULL DEFAULT 10,
  hidden INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(tagset_id, tag_id)
) WITHOUT ROWID;
CREATE INDEX tag_styles_tag ON tag_styles(tag_id);
INSERT INTO tagsets(name) VALUES ('Default');
"#,
    r#"
-- Online lookup across several sites: a gallery can be queued once per site
-- (the next site in line takes over when one finds nothing), and keeps every
-- link it was found under. galleries.source_url stays the first known link.
CREATE TABLE lookup_queue_v2(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  site TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending',
  remote TEXT NOT NULL DEFAULT '',
  confidence REAL NOT NULL DEFAULT 0,
  attempts INTEGER NOT NULL DEFAULT 0,
  detail TEXT NOT NULL DEFAULT '',
  queued_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  -- Sites still to try, in order, if this one finds nothing (comma-separated).
  then_sites TEXT NOT NULL DEFAULT '',
  PRIMARY KEY(gallery_id, site)
) WITHOUT ROWID;
INSERT INTO lookup_queue_v2(gallery_id, site, state, remote, confidence, attempts, detail, queued_at, updated_at)
  SELECT gallery_id, site, state, remote, confidence, attempts, detail, queued_at, updated_at FROM lookup_queue;
DROP TABLE lookup_queue;
ALTER TABLE lookup_queue_v2 RENAME TO lookup_queue;
CREATE INDEX lookup_queue_state ON lookup_queue(site, state, queued_at);
CREATE TABLE gallery_sources(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  url TEXT NOT NULL,
  site TEXT NOT NULL DEFAULT '',
  added_at INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(gallery_id, url)
) WITHOUT ROWID;
INSERT INTO gallery_sources(gallery_id, url, site)
  SELECT id, source_url, CASE WHEN source_url LIKE '%exhentai.org/%' THEN 'exhentai' WHEN source_url LIKE '%e-hentai.org/%' THEN 'e-hentai' ELSE '' END
  FROM galleries WHERE source_url IS NOT NULL AND source_url<>'';
"#,
    r#"
-- Short language forms in folder names ([Eng], [中国翻訳]) are recognised now;
-- galleries indexed before get their language tag after this step (see migrate).
UPDATE galleries SET id=id WHERE 0;
"#,
    r#"
-- Highlights without a namespace are matched by name when shown; the copies
-- made of them for each namespace (identical values) go. Tags are looked up by name.
CREATE INDEX IF NOT EXISTS tags_name ON tags(name);
DELETE FROM tag_styles WHERE EXISTS (
  SELECT 1 FROM tags t JOIN tags b ON b.namespace='' AND b.name=t.name AND b.id<>t.id
  JOIN tag_styles bs ON bs.tag_id=b.id AND bs.tagset_id=tag_styles.tagset_id
  WHERE t.id=tag_styles.tag_id AND t.namespace<>''
    AND bs.color=tag_styles.color AND bs.weight=tag_styles.weight AND bs.hidden=tag_styles.hidden);
"#,
    r#"
-- Tag weights run from -99 to 99, as on E-Hentai; "watched" kept from its My Tags.
UPDATE tag_styles SET weight=99 WHERE weight>99;
-- (The watched column is added in migrate(), only when missing.)
"#,
    r#"
-- Matches the lookup made on its own get internal:auto matched: a done entry at
-- or above the default acceptance (0.85) that nobody reviewed or linked by hand.
INSERT OR IGNORE INTO tags(namespace, name) VALUES ('internal', 'auto matched');
INSERT OR IGNORE INTO gallery_tags(gallery_id, tag_id, source)
  SELECT DISTINCT q.gallery_id, (SELECT id FROM tags WHERE namespace='internal' AND name='auto matched'), 0
  FROM lookup_queue q WHERE q.state='done' AND q.confidence >= 0.85
    AND NOT EXISTS (SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id
                    WHERE gt.gallery_id=q.gallery_id AND t.namespace='internal' AND t.name IN ('reviewed', 'linked by hand'));
"#,
    r#"
-- Gallery pages sent by the browser companion, waiting for their download to be scanned.
CREATE TABLE IF NOT EXISTS pending_links(
  url TEXT PRIMARY KEY,
  data TEXT NOT NULL,
  added_at INTEGER NOT NULL
) WITHOUT ROWID;
"#,
    r#"
-- Archive downloads handed over by the browser (or pasted by hand).
-- state: queued, active, paused, done, failed.
CREATE TABLE IF NOT EXISTS downloads(
  id INTEGER PRIMARY KEY,
  url TEXT NOT NULL,
  gallery_url TEXT NOT NULL DEFAULT '',
  name TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'queued',
  bytes_done INTEGER NOT NULL DEFAULT 0,
  bytes_total INTEGER NOT NULL DEFAULT 0,
  error TEXT NOT NULL DEFAULT '',
  dest TEXT NOT NULL DEFAULT '',
  linked INTEGER NOT NULL DEFAULT 0,
  added_at INTEGER NOT NULL,
  finished_at INTEGER
);
"#,
    r#"
-- Downloads keep the gallery page the browser sent with them (column added in migrate()).
SELECT 1
"#,
    r#"
-- Downloads count their failed tries across restarts (column added in migrate()).
SELECT 1
"#,
    r#"
-- Downloads note how they relate to the library (column added in migrate()).
SELECT 1
"#,
    r#"
-- Galleries linked by hand while their lookup had found nothing (or failed, or waited) count as matched.
UPDATE lookup_queue SET state='done', detail='linked by hand'
 WHERE state IN ('none', 'failed', 'review', 'pending')
   AND gallery_id IN (SELECT id FROM galleries WHERE source_url IS NOT NULL);
"#,
    r#"
-- Where each linked gallery sits in its version chain on the site (see chain.rs).
CREATE TABLE IF NOT EXISTS gallery_chain(
  gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE,
  gid INTEGER NOT NULL,
  first_gid INTEGER NOT NULL,
  current_gid INTEGER NOT NULL,
  current_url TEXT NOT NULL DEFAULT '',
  checked_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS gallery_chain_first ON gallery_chain(first_gid);
"#,
    r#"
-- {…} groups in names are read as groups now (fixed in migrate()).
SELECT 1
"#,
    r#"
-- Gentler pacing after a temporary ban at one search every 5 s: the old default (and
-- anything faster) gives way to the new one. Columns added in migrate().
DELETE FROM settings WHERE key LIKE 'lookup_search_ms%' AND CAST(value AS INTEGER) <= 5000;
"#,
    r#"
-- Tags remember the site they came from, and galleries which site's metadata they show
-- (columns added in migrate()).
SELECT 1
"#,
    r#"
-- What the lookup decided, and what was made of it in review, for its statistics
-- (see lookup_stats.rs). Kept when a gallery goes: titles are copied in.
CREATE TABLE IF NOT EXISTS lookup_events(
  id INTEGER PRIMARY KEY,
  at INTEGER NOT NULL,
  gallery_id INTEGER NOT NULL,
  site TEXT NOT NULL,
  kind TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  confidence REAL NOT NULL DEFAULT 0,
  rank INTEGER,
  matcher INTEGER NOT NULL DEFAULT 0,
  local_title TEXT NOT NULL DEFAULT '',
  local_pages INTEGER NOT NULL DEFAULT 0,
  remote_title TEXT NOT NULL DEFAULT '',
  remote_pages INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS lookup_events_at ON lookup_events(at);
CREATE INDEX IF NOT EXISTS lookup_events_gallery ON lookup_events(gallery_id, site);
"#,
    r#"
-- A gallery here compared page by page with one on the site (pandeh_lookup::compare): the
-- site's page list is read a page at a time through the lookup queue's pace.
CREATE TABLE IF NOT EXISTS page_compare(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  url TEXT NOT NULL,
  site TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending',
  next_p INTEGER NOT NULL DEFAULT 0,
  site_pages TEXT NOT NULL DEFAULT '[]',
  total INTEGER NOT NULL DEFAULT 0,
  result TEXT NOT NULL DEFAULT '',
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(gallery_id, url)
);
"#,
    r#"
-- A name chosen by hand for a download that has not finished: it is saved under it.
-- (downloads.rename_to: added in migrate(), only where it is missing.)
"#,
    r#"
-- Galleries renamed on disk in bulk (pandeh_core::rename), a batch at a time, so a batch can be undone.
CREATE TABLE IF NOT EXISTS rename_log(
  batch INTEGER NOT NULL,
  gallery_id INTEGER NOT NULL,
  old_name TEXT NOT NULL,
  new_name TEXT NOT NULL,
  at INTEGER NOT NULL,
  undone INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS rename_log_batch ON rename_log(batch);
"#,
    r#"
-- Galleries linked from the browser after the lookup found nothing for them stayed on
-- the Not found (or Failed) shelf; linked, they count as matched.
UPDATE lookup_queue SET state='done', detail=''
 WHERE state IN ('none', 'failed') AND gallery_id IN (SELECT id FROM galleries WHERE source_url IS NOT NULL);
"#,
    r#"
-- Galleries the user said are not doubled (pandeh_core::doubles), until their files change.
CREATE TABLE IF NOT EXISTS doubles_ignored(
  gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL
);
"#,
    r#"
-- Doubled pages compared by content (pandeh_core::doubles::verify), once per version of a
-- gallery: how many pages are byte-for-byte copies, and which ("1,2;5,6").
CREATE TABLE IF NOT EXISTS doubles_checked(
  gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL,
  extra INTEGER NOT NULL,
  sets TEXT NOT NULL
);
"#,
    r#"
-- How far each was checked: 1 = the start, middle and end of each file, 2 = whole files
-- (what every earlier row was).
-- (doubles_checked.level: added in migrate(), only where it is missing.)
"#,
    r#"
-- How many pages the linked gallery has on its site (galleries.site_pages, 0 = not known):
-- added in migrate(), and filled in there for galleries already linked.
"#,
    r#"
-- The linked gallery's own titles on its site (galleries.site_title, site_title_jpn) and
-- its description (galleries.description: the uploader's first comment, or the site's):
-- added in migrate(), only where missing.
"#,
    r#"
-- Galleries linked to Schale or HDoujin were queued for their metadata by "Refresh tags",
-- but those sites are only known from the browser and never asked: the entries waited for
-- ever. Gone; the galleries are linked already.
DELETE FROM lookup_queue WHERE site IN ('schale', 'hdoujin') AND state IN ('pending', 'identified', 'review');
"#,
    r#"
-- Whether each library folder's pages are kept in the local page cache (roots.cache_mode:
-- 0 automatic, 1 always, 2 never): added in migrate().
"#,
    r#"
-- When the uploader's comment was last looked for on the gallery's page by the background
-- pass (galleries.comment_read_at, ms; 0 never): added in migrate().
"#,
    r#"
-- The last Find Duplicate Galleries result, kept like Doubled pages' (pandeh_core::dupes::save):
-- one row per member of each group, with the member's fingerprint when it was found, so a
-- member whose files changed since drops out when the groups are read back.
CREATE TABLE IF NOT EXISTS dupe_groups(
  group_no INTEGER NOT NULL,
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL,
  exact INTEGER NOT NULL,
  score REAL NOT NULL,
  reasons TEXT NOT NULL,
  found_at INTEGER NOT NULL,
  PRIMARY KEY(group_no, gallery_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS dupe_groups_gallery ON dupe_groups(gallery_id);
"#,
    r#"
-- A name saved twice, "Title (1)", gave the gallery the tag parody:1: those imported
-- tags are removed in migrate() (crate::meta::fix_number_parodies).
"#,
    r#"
-- Galleries matched on a site with namespaced tags drop the tags guessed from their folder
-- names (a magazine in round brackets read as a parody): done in migrate()
-- (crate::meta::drop_folder_tags_after_match), as every match does from now on.
"#,
    r#"
-- Decisions taken in the Dupe Checker, with what is needed to take them back exactly
-- (crate::history): Not duplicates, Not versions, Mark as chapter, Use the newer one, Not doubled.
CREATE TABLE IF NOT EXISTS history(
  id INTEGER PRIMARY KEY,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL,
  summary TEXT NOT NULL,
  undo TEXT NOT NULL,
  undone_at INTEGER
);
-- Whole-file hashes of pages, for matching pages by content across galleries (renamed
-- files); a page's row holds while its size and date are unchanged.
CREATE TABLE IF NOT EXISTS page_hashes(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL,
  size_bytes INTEGER NOT NULL,
  mtime INTEGER NOT NULL,
  hash BLOB NOT NULL,
  PRIMARY KEY(gallery_id, idx)
) WITHOUT ROWID;
"#,
    r#"
-- Every manual change goes in the history, not only Dupe Checker decisions: each entry
-- says which galleries it touched (history.ids, added in migrate()), so one can't be undone
-- over a later change to the same galleries.
"#,
    r#"
-- Your own comment on a gallery (galleries.user_comment, added in migrate()), found with
-- comment: in the search.
"#,
    r#"
-- Favorite notes sent from the browser for galleries not in the library yet, by
-- E-Hentai/ExHentai gallery number: the comment of the gallery linked to it later.
CREATE TABLE IF NOT EXISTS waiting_notes(
  gid INTEGER PRIMARY KEY,
  note TEXT NOT NULL,
  at INTEGER NOT NULL
);
"#,
    r#"
-- When the background note pass looked at a gallery's favorites popup
-- (galleries.note_read_at, ms; 0 never): added in migrate().
"#,
    r#"
-- The linked site's average rating (galleries.site_rating, 0 not known) and when it was
-- read (site_rating_at, ms), added in migrate(). galleries.rating, yours, takes half stars
-- from here on (3.5 is stored as a real number; whole stars stay whole).
"#,
    r#"
-- How a download is fetched (downloads.mode, added in migrate()): '' an archive link,
-- 'images' an E-Hentai/ExHentai gallery image by image (its url is the gallery page).
"#,
    r#"
-- The linked gallery's size on its site, in bytes (galleries.site_size, 0 not known;
-- the total of its original files), added in migrate().
"#,
    r#"
-- What Koakuma keeps from an E-Hentai gallery, as its search by `source:` answered, for
-- the browser companion's listing marks: the gallery's E-Hentai number, Koakuma's gallery
-- numbers kept from it (comma separated; '' none), and when Koakuma was asked (ms).
CREATE TABLE IF NOT EXISTS koakuma_kept(
  eh_gid INTEGER PRIMARY KEY,
  kept TEXT NOT NULL DEFAULT '',
  checked_at INTEGER NOT NULL
);
"#,
    r#"
-- A gallery's chapters, as its Koakuma gallery marks them: pages first_page to last_page
-- (from 1, both included) under a title. galleries.chapters_read_at (ms; 0 never), added in
-- migrate(), says when Koakuma was last asked, chapters or none.
CREATE TABLE IF NOT EXISTS chapters(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  first_page INTEGER NOT NULL,
  last_page INTEGER NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  site TEXT NOT NULL DEFAULT '',
  PRIMARY KEY(gallery_id, first_page)
) WITHOUT ROWID;
"#,
    r#"
-- Torrents sent from the browser and handed to the user's torrent client: what the .torrent
-- says (its v1 info hash, name, and files as JSON [[path, bytes], ...]; single: one file
-- rather than a folder), the gallery page it was sent from (its link, and the page's data
-- as the companion read it, '' none), whether it was made for an older version, and the
-- gallery here it was linked to once downloaded. Never the tracker address or the
-- torrent's own link: a personalized torrent's carry the user's key.
CREATE TABLE IF NOT EXISTS torrents(
  info_hash TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  files TEXT NOT NULL,
  single INTEGER NOT NULL,
  size INTEGER NOT NULL,
  gallery_url TEXT NOT NULL DEFAULT '',
  sent TEXT NOT NULL DEFAULT '',
  outdated INTEGER NOT NULL DEFAULT 0,
  added_at INTEGER NOT NULL,
  fetched_at INTEGER NOT NULL DEFAULT 0,
  gallery_id INTEGER,
  linked_at INTEGER NOT NULL DEFAULT 0
);
"#,
    r#"
-- (torrents.piece_length, .pieces and .pads: what checking a torrent's download takes,
-- each piece's SHA-1 and the padding between files; added in migrate().)
SELECT 1;
"#,
    r#"
-- Two copies here that a site's gallery pages say are an older and a newer version of one
-- gallery (Koakuma's and HDoujin's "Parent:" and "There are newer versions" links, read by
-- the browser companion): for sites whose version history PandEH can't read itself.
-- E-Hentai's is in gallery_chain.
CREATE TABLE IF NOT EXISTS version_links(
  older INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  newer INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  site TEXT NOT NULL DEFAULT '',
  seen_at INTEGER NOT NULL,
  PRIMARY KEY(older, newer)
) WITHOUT ROWID;
"#,
    r#"
-- What a language model suggested for a gallery (Tools → AI check), waiting for the user:
-- task 'review' (which of the lookup's candidates is it: choice the candidate's link and
-- title, '' none of them). state: new, accepted, dismissed. Suggestions are only
-- suggestions: nothing changes until one is accepted.
CREATE TABLE IF NOT EXISTS ai_suggestions(
  gallery_id INTEGER NOT NULL REFERENCES galleries(id) ON DELETE CASCADE,
  task TEXT NOT NULL,
  site TEXT NOT NULL DEFAULT '',
  choice_url TEXT NOT NULL DEFAULT '',
  choice_title TEXT NOT NULL DEFAULT '',
  confidence REAL NOT NULL DEFAULT 0,
  reason TEXT NOT NULL DEFAULT '',
  model TEXT NOT NULL DEFAULT '',
  at INTEGER NOT NULL,
  state TEXT NOT NULL DEFAULT 'new',
  PRIMARY KEY(gallery_id, task)
) WITHOUT ROWID;
"#,
];

/// Open (creating if needed) the index database and bring it up to date.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
    configure(&conn)?;
    migrate(&conn)?;
    once(&conn)?;
    Ok(conn)
}

/// Passes over the library done once, marked in the settings (no change to the tables, so an
/// older PandEH still opens the database).
fn once(conn: &Connection) -> Result<()> {
    // The signed-in user's favorites on E-Hentai and ExHentai (gallery numbers), as their
    // favorites list last showed them (see pandeh_lookup::note_favorites). Created here rather
    // than as a migration, so an older PandEH still opens the database.
    conn.execute_batch("CREATE TABLE IF NOT EXISTS site_favorites(gid INTEGER PRIMARY KEY, seen_at INTEGER NOT NULL, category TEXT NOT NULL DEFAULT '')")?;
    // The favorite category's name (empty while not known), added after the table first was.
    add_column(
        conn,
        "site_favorites",
        "category",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    // Why a gallery is in the delete queue (trash::Reason; empty for ones queued before).
    add_column(conn, "delete_queue", "reason", "TEXT NOT NULL DEFAULT ''")?;
    // Copies of one gallery shown as one (crate::groups).
    conn.execute_batch(crate::groups::TABLES)?;
    // event: tags for galleries indexed before there were any (v2: from the site's title too).
    if get_setting(conn, "event_tags_v2").is_none() {
        crate::meta::add_event_tags(conn)?;
        set_setting(conn, "event_tags_v2", "1")?;
    }
    // Titles read whole from names whose circle's "]" was left out ("(C77) [Circle (Artist)
    // Title [English]"), which then sorted by the event and circle: read again.
    if get_setting(conn, "unclosed_circle_titles_v1").is_none() {
        crate::meta::fix_unclosed_circles(conn)?;
        set_setting(conn, "unclosed_circle_titles_v1", "1")?;
    }
    // Undo entries for renames that changed nothing ("Renamed X to X"), which blocked undoing
    // older changes to the same gallery.
    if get_setting(conn, "renames_to_itself_dropped").is_none() {
        crate::history::drop_renames_to_itself(conn)?;
        set_setting(conn, "renames_to_itself_dropped", "1")?;
    }
    // Categories in the Default tagset at the top weight, so they are listed first whatever
    // an imported tagset weighs; ones added before at weight 0 (the old "Add categories")
    // move up too. Numbers set by hand since are left alone.
    if get_setting(conn, "category_weights_v1").is_none() {
        conn.execute(
            "UPDATE tag_styles SET weight=?1 WHERE weight=0 AND tag_id IN (SELECT id FROM tags WHERE namespace='category')",
            [crate::styles::CATEGORY_WEIGHT],
        )?;
        let default: Option<i64> = conn
            .query_row("SELECT id FROM tagsets WHERE name='Default'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(set) = default {
            crate::styles::add_categories(conn, set)?;
        }
        set_setting(conn, "category_weights_v1", "1")?;
    }
    // One publisher under one name whichever site named it (tags::PUBLISHER_NAMES): galleries
    // tagged under another site's name move to it. Bump the setting when that list grows.
    if get_setting(conn, "publisher_names_v1").is_none() {
        crate::tags::merge_publisher_names(conn)?;
        set_setting(conn, "publisher_names_v1", "1")?;
    }
    // Galleries linked on e-hentai.org that only ExHentai still shows had their uploader comment
    // asked for at the wrong address, and were noted as having none: looked for once more.
    if get_setting(conn, "comments_on_exhentai_v1").is_none() {
        conn.execute(
            "UPDATE galleries SET comment_read_at=0 WHERE comment_read_at>0 AND description=''
                AND id IN (SELECT gallery_id FROM gallery_sources WHERE site='e-hentai')",
            [],
        )?;
        set_setting(conn, "comments_on_exhentai_v1", "1")?;
    }
    Ok(())
}

pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    configure(&conn)?;
    migrate(&conn)?;
    once(&conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=ON;
         PRAGMA temp_store=MEMORY;
         PRAGMA cache_size=-65536;
         PRAGMA mmap_size=268435456;",
    )?;
    add_regexp(conn)?;
    add_title_key(conn)?;
    add_this_machine(conn)?;
    Ok(())
}

/// `this_machine()`: this computer's name, for ROOT_PATH.
fn add_this_machine(conn: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    conn.create_scalar_function(
        "this_machine",
        0,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |_| Ok(machine_name()),
    )?;
    Ok(())
}

/// `title_key(text)`: what titles and folder names are sorted by (natsort::title_key).
fn add_title_key(conn: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    conn.create_scalar_function(
        "title_key",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            Ok(match ctx.get_raw(0) {
                rusqlite::types::ValueRef::Text(t) => {
                    crate::natsort::title_key(&String::from_utf8_lossy(t))
                }
                _ => Vec::new(),
            })
        },
    )?;
    Ok(())
}

/// `text REGEXP pattern` for search patterns between slashes (crate::search). The pattern
/// is compiled once per query (SQLite keeps it with the statement), not once per row.
pub fn add_regexp(conn: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    conn.create_scalar_function(
        "regexp",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let re = ctx.get_or_create_aux(
                0,
                |v| -> std::result::Result<regex::Regex, Box<dyn std::error::Error + Send + Sync>> {
                    Ok(regex::RegexBuilder::new(v.as_str()?)
                        .case_insensitive(true)
                        .size_limit(1 << 20)
                        .build()?)
                },
            )?;
            let text = match ctx.get_raw(1) {
                rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t),
                _ => return Ok(false),
            };
            Ok(re.is_match(&text))
        },
    )?;
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM pragma_table_info(?1) WHERE name=?2")?
        .exists([table, column])?)
}

/// Add a column unless the table has it already (so the step can be repeated safely).
fn add_column(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    if !has_column(conn, table, column)? {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

/// Columns added to tables after they were first made: (the version that adds it, table,
/// column, declaration). Not in MIGRATIONS, as ALTER TABLE has no "if missing".
const COLUMNS: &[(usize, &str, &str, &str)] = &[
    (10, "tag_styles", "watched", "INTEGER NOT NULL DEFAULT 0"),
    (14, "downloads", "data", "TEXT NOT NULL DEFAULT ''"),
    (15, "downloads", "failures", "INTEGER NOT NULL DEFAULT 0"),
    (16, "downloads", "note", "TEXT NOT NULL DEFAULT ''"),
    // Requests since the last rest, when a ban ends, and slower pacing after one.
    (20, "lookup_sites", "streak", "INTEGER NOT NULL DEFAULT 0"),
    (
        20,
        "lookup_sites",
        "banned_until",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (
        20,
        "lookup_sites",
        "slow_until",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (21, "gallery_tags", "site", "TEXT NOT NULL DEFAULT ''"),
    (21, "galleries", "meta_site", "TEXT NOT NULL DEFAULT ''"),
    (24, "downloads", "rename_to", "TEXT NOT NULL DEFAULT ''"),
    (29, "doubles_checked", "level", "INTEGER NOT NULL DEFAULT 2"),
    (30, "galleries", "site_pages", "INTEGER NOT NULL DEFAULT 0"),
    (31, "galleries", "site_title", "TEXT NOT NULL DEFAULT ''"),
    (
        31,
        "galleries",
        "site_title_jpn",
        "TEXT NOT NULL DEFAULT ''",
    ),
    (31, "galleries", "description", "TEXT NOT NULL DEFAULT ''"),
    (33, "roots", "cache_mode", "INTEGER NOT NULL DEFAULT 0"),
    (
        34,
        "galleries",
        "comment_read_at",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (39, "history", "ids", "TEXT NOT NULL DEFAULT ''"),
    (40, "galleries", "user_comment", "TEXT NOT NULL DEFAULT ''"),
    (
        42,
        "galleries",
        "note_read_at",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (43, "galleries", "site_rating", "REAL NOT NULL DEFAULT 0"),
    (
        43,
        "galleries",
        "site_rating_at",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (44, "downloads", "mode", "TEXT NOT NULL DEFAULT ''"),
    (45, "galleries", "site_size", "INTEGER NOT NULL DEFAULT 0"),
    (
        47,
        "galleries",
        "chapters_read_at",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (49, "torrents", "piece_length", "INTEGER NOT NULL DEFAULT 0"),
    (49, "torrents", "pieces", "BLOB NOT NULL DEFAULT x''"),
    (49, "torrents", "pads", "TEXT NOT NULL DEFAULT '[]'"),
];

fn user_version(conn: &Connection) -> Result<usize> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(v as usize)
}

/// How long `in_steps` keeps others from writing at a time, and how long it then leaves them.
/// SQLite tries again after 1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50 and then every 100 ms, so
/// a click that writes gets in between two steps within a moment.
const STEP: std::time::Duration = std::time::Duration::from_millis(100);
const STEP_GAP: std::time::Duration = std::time::Duration::from_millis(30);

/// What `in_steps` did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Steps {
    pub done: usize,
    /// Left as they were, and why the first of them was.
    pub failed: usize,
    pub why: Option<String>,
}

/// Change many things, saved every tenth of a second: neither a save to disk for each, nor
/// everyone else kept from writing until the last (which froze the window for as long as a
/// library takes). Each is done whole or not at all; one that fails is counted and the rest
/// go on. Inside a transaction already begun, it is all part of that one.
pub fn in_steps<T>(
    conn: &Connection,
    items: &[T],
    mut each: impl FnMut(&Connection, &T) -> Result<()>,
) -> Result<Steps> {
    let own = conn.is_autocommit();
    let run = |sql: &str| -> Result<()> {
        conn.prepare_cached(sql)?.execute([])?;
        Ok(())
    };
    let mut out = Steps::default();
    let mut left = items.iter().peekable();
    while left.peek().is_some() {
        if own {
            run("BEGIN IMMEDIATE")?;
        }
        let began = std::time::Instant::now();
        let step = (|| -> Result<()> {
            for item in left.by_ref() {
                run("SAVEPOINT one")?;
                match each(conn, item) {
                    Ok(()) => out.done += 1,
                    Err(e) => {
                        run("ROLLBACK TO one")?;
                        out.failed += 1;
                        out.why.get_or_insert_with(|| format!("{e:#}"));
                    }
                }
                run("RELEASE one")?;
                if own && began.elapsed() >= STEP {
                    break;
                }
            }
            if own {
                run("COMMIT")?;
            }
            Ok(())
        })();
        if step.is_err() && own {
            let _ = conn.execute_batch("ROLLBACK");
        }
        step?;
        if own && left.peek().is_some() {
            std::thread::sleep(STEP_GAP);
        }
    }
    Ok(out)
}

/// Run `f` in one transaction: all of it is kept, or none.
fn in_transaction(conn: &Connection, f: impl FnOnce() -> Result<()>) -> Result<()> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let done = f().and_then(|()| Ok(conn.execute_batch("COMMIT")?));
    if done.is_err() {
        let _ = conn.execute_batch("ROLLBACK");
    }
    done
}

fn migrate(conn: &Connection) -> Result<()> {
    let version = user_version(conn)?;
    if version > MIGRATIONS.len() {
        bail!("database is from a newer version of the app (schema {version})");
    }
    for to in version + 1..=MIGRATIONS.len() {
        // The new version is written with everything that makes it, so a step that fails or
        // is cut short is done again from its start the next time.
        in_transaction(conn, || {
            // Another connection may have done it while this one waited.
            if user_version(conn)? >= to {
                return Ok(());
            }
            conn.execute_batch(MIGRATIONS[to - 1])?;
            for (_, table, column, decl) in COLUMNS.iter().filter(|c| c.0 == to) {
                add_column(conn, table, column, decl)?;
            }
            fill_in(conn, to, version > 0)?;
            conn.execute_batch(&format!("PRAGMA user_version={to}"))?;
            Ok(())
        })
        .with_context(|| format!("migration {to}"))?;
    }
    // Before 1.0 the version was written ahead of its columns: one cut short in between
    // left a database without them.
    let mut missing = false;
    for (_, table, column, _) in COLUMNS {
        missing |= !has_column(conn, table, column)?;
    }
    if missing {
        in_transaction(conn, || {
            for (_, table, column, decl) in COLUMNS {
                add_column(conn, table, column, decl)?;
            }
            Ok(())
        })
        .context("adding missing columns")?;
    }
    Ok(())
}

/// What a migration does to the rows already there (`upgrading`: not a new database).
/// Runs inside the migration's transaction.
fn fill_in(conn: &Connection, to: usize, upgrading: bool) -> Result<()> {
    match to {
        // Galleries indexed before metadata import existed get titles and tags from their folder names.
        3 if upgrading => {
            let steps = crate::meta::reimport_names(conn)?;
            if let Some(why) = steps.why {
                bail!("{why}");
            }
        }
        8 if upgrading => {
            crate::meta::add_missing_languages(conn)?;
        }
        9 if upgrading => {
            crate::meta::fix_language_parodies(conn)?;
        }
        19 if upgrading => {
            crate::meta::fix_curly_groups(conn)?;
        }
        20 => {
            // A site stopped by a ban before this: half speed for a day once resumed.
            conn.execute(
                "UPDATE lookup_sites SET slow_until=?1 WHERE halted LIKE '%banned%'",
                [crate::now_ms() + 24 * 3_600_000],
            )?;
        }
        21 => {
            // Galleries matched before: their metadata came from E-Hentai or ExHentai.
            conn.execute_batch(
                "UPDATE galleries SET meta_site=(SELECT site FROM gallery_sources s WHERE s.gallery_id=galleries.id AND s.site IN ('e-hentai', 'exhentai') ORDER BY s.added_at LIMIT 1)
                  WHERE meta_site='' AND EXISTS (SELECT 1 FROM gallery_sources s WHERE s.gallery_id=galleries.id AND s.site IN ('e-hentai', 'exhentai'))",
            )?;
        }
        30 => {
            // Linked galleries whose metadata was applied and whose page count was not marked
            // as differing: the site had as many pages as here.
            conn.execute(
                "UPDATE galleries SET site_pages=page_count WHERE source_url IS NOT NULL AND meta_site<>''
                   AND id NOT IN (SELECT gt.gallery_id FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE t.namespace='internal' AND t.name='page mismatch')",
                [],
            )?;
        }
        36 if upgrading => {
            crate::meta::fix_number_parodies(conn)?;
        }
        37 if upgrading => {
            crate::meta::drop_folder_tags_after_match(conn, None)?;
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootRole {
    Library,
    Inbox,
}

impl RootRole {
    pub fn as_str(self) -> &'static str {
        match self {
            RootRole::Library => "library",
            RootRole::Inbox => "inbox",
        }
    }
    pub fn parse(s: &str) -> RootRole {
        if s == "inbox" {
            RootRole::Inbox
        } else {
            RootRole::Library
        }
    }
}

#[derive(Clone, Debug)]
pub struct Root {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub role: RootRole,
    /// Whether pages read from it are kept in the local page cache.
    pub cache: CacheMode,
}

/// Keeping a library folder's pages in the local page cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheMode {
    /// On a network share or a hard disk: yes; on an SSD: no.
    #[default]
    Auto,
    Always,
    Never,
}

impl CacheMode {
    pub const ALL: [CacheMode; 3] = [CacheMode::Auto, CacheMode::Always, CacheMode::Never];

    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => CacheMode::Always,
            2 => CacheMode::Never,
            _ => CacheMode::Auto,
        }
    }

    pub fn as_i64(self) -> i64 {
        match self {
            CacheMode::Auto => 0,
            CacheMode::Always => 1,
            CacheMode::Never => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CacheMode::Auto => "Automatic",
            CacheMode::Always => "Always",
            CacheMode::Never => "Never",
        }
    }

    /// Whether a folder on this kind of drive is cached.
    pub fn caches(self, kind: crate::platform::DriveKind) -> bool {
        use crate::platform::DriveKind;
        match self {
            CacheMode::Always => true,
            CacheMode::Never => false,
            CacheMode::Auto => matches!(kind, DriveKind::Network | DriveKind::Hdd),
        }
    }
}

pub fn set_root_cache(conn: &Connection, root_id: i64, mode: CacheMode) -> Result<()> {
    conn.execute(
        "UPDATE roots SET cache_mode=?2 WHERE id=?1",
        params![root_id, mode.as_i64()],
    )?;
    Ok(())
}

pub fn add_root(conn: &Connection, name: &str, path: &str, role: RootRole) -> Result<i64> {
    conn.execute(
        "INSERT INTO roots(name, path, role) VALUES (?1, ?2, ?3)",
        params![name, path, role.as_str()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// SQL: where the library folder `r` (of `roots`) is on this computer. `roots.path` alone is
/// where it was when it was added: after the library moved, that is the wrong place.
pub const ROOT_PATH: &str = "COALESCE((SELECT l.path FROM root_locations l WHERE l.root_id=r.id AND l.machine=this_machine()), r.path)";

pub fn list_roots(conn: &Connection) -> Result<Vec<Root>> {
    let mut st = conn.prepare(&format!(
        "SELECT r.id, r.name, {ROOT_PATH}, r.role, r.cache_mode FROM roots r ORDER BY r.id"
    ))?;
    let rows = st.query_map([], |r| {
        Ok(Root {
            id: r.get(0)?,
            name: r.get(1)?,
            path: r.get(2)?,
            role: RootRole::parse(&r.get::<_, String>(3)?),
            cache: CacheMode::from_i64(r.get(4)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// This computer's name: roots can live at a different path on each machine.
pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "default".into())
}

/// Point a root at a new location on this machine (the library moved, or the
/// data folder traveled to another computer). Other machines keep theirs.
pub fn set_root_path(conn: &Connection, id: i64, path: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO root_locations(root_id, machine, path) VALUES (?1, ?2, ?3)
         ON CONFLICT(root_id, machine) DO UPDATE SET path=excluded.path",
        params![id, machine_name(), path],
    )?;
    Ok(())
}

/// Remember a link a gallery is found under. The first one known also
/// becomes `galleries.source_url`; later ones (the same gallery uploaded
/// elsewhere) are kept alongside it.
pub fn add_source(conn: &Connection, gallery_id: i64, url: &str, site: &str) -> Result<()> {
    let url = url.trim();
    if url.is_empty() {
        return Ok(());
    }
    conn.prepare_cached("INSERT OR IGNORE INTO gallery_sources(gallery_id, url, site, added_at) VALUES (?1, ?2, ?3, ?4)")?
        .execute(rusqlite::params![gallery_id, url, site, crate::now_ms()])?;
    // A link kept without its site (from a metadata file) gets it once a site claims it.
    if !site.is_empty() {
        conn.prepare_cached(
            "UPDATE gallery_sources SET site=?3 WHERE gallery_id=?1 AND url=?2 AND site=''",
        )?
        .execute(rusqlite::params![gallery_id, url, site])?;
    }
    conn.prepare_cached("UPDATE galleries SET source_url=?2 WHERE id=?1 AND source_url IS NULL")?
        .execute(rusqlite::params![gallery_id, url])?;
    // A favorite note sent from the browser before this gallery was here comes in now.
    if let Some((gid, _)) = crate::chain::gallery_ids(url) {
        apply_waiting_note(conn, gallery_id, gid)?;
    }
    Ok(())
}

/// Keep a favorite note for an E-Hentai/ExHentai gallery number not in the library yet
/// (favorited, then downloaded): it becomes the comment of whichever gallery gets linked
/// to that number. An empty note forgets one kept.
pub fn keep_waiting_note(conn: &Connection, gid: i64, note: &str) -> Result<()> {
    let note = note.trim();
    if note.is_empty() {
        conn.execute("DELETE FROM waiting_notes WHERE gid=?1", [gid])?;
    } else {
        conn.execute(
            "INSERT INTO waiting_notes(gid, note, at) VALUES (?1, ?2, ?3) ON CONFLICT(gid) DO UPDATE SET note=excluded.note, at=excluded.at",
            rusqlite::params![gid, note, crate::now_ms()],
        )?;
    }
    Ok(())
}

/// The note kept for `gid`, put into the gallery's comment: as it is when there is none,
/// added on a line of its own when there is a different one. Returns whether one came in.
pub fn apply_waiting_note(conn: &Connection, gallery_id: i64, gid: i64) -> Result<bool> {
    let note: Option<String> = conn
        .query_row("SELECT note FROM waiting_notes WHERE gid=?1", [gid], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(note) = note else { return Ok(false) };
    conn.execute(
        "UPDATE galleries SET user_comment = CASE
             WHEN user_comment='' THEN ?2
             WHEN instr(user_comment, ?2) > 0 THEN user_comment
             ELSE user_comment || char(10) || ?2 END
         WHERE id=?1",
        rusqlite::params![gallery_id, note],
    )?;
    conn.execute("DELETE FROM waiting_notes WHERE gid=?1", [gid])?;
    Ok(true)
}

/// Put a new link in an old one's place (the site moved the gallery): its main link too,
/// if the old one was. Linked to the new one already, the old one just goes.
pub fn replace_source(
    conn: &Connection,
    gallery_id: i64,
    old: &str,
    new: &str,
    site: &str,
) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE OR IGNORE gallery_sources SET url=?3, site=?4 WHERE gallery_id=?1 AND url=?2",
        rusqlite::params![gallery_id, old, new, site],
    )?;
    tx.execute(
        "DELETE FROM gallery_sources WHERE gallery_id=?1 AND url=?2",
        rusqlite::params![gallery_id, old],
    )?;
    tx.execute(
        "UPDATE galleries SET source_url=?3 WHERE id=?1 AND source_url=?2",
        rusqlite::params![gallery_id, old, new],
    )?;
    tx.commit()?;
    Ok(())
}

/// Forget a link. If it was the main one, the oldest remaining link takes its place.
pub fn remove_source(conn: &Connection, gallery_id: i64, url: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM gallery_sources WHERE gallery_id=?1 AND url=?2",
        rusqlite::params![gallery_id, url],
    )?;
    conn.execute(
        "UPDATE galleries SET source_url=(SELECT url FROM gallery_sources WHERE gallery_id=?1 ORDER BY added_at, url LIMIT 1) WHERE id=?1 AND source_url=?2",
        rusqlite::params![gallery_id, url],
    )?;
    let left: i64 = conn.query_row(
        "SELECT COUNT(*) FROM gallery_sources WHERE gallery_id=?1",
        [gallery_id],
        |r| r.get(0),
    )?;
    if left == 0 {
        // A match the lookup made on its own, taken back: counted in its statistics.
        if crate::internal::has(conn, gallery_id, crate::internal::AUTO_MATCHED)? {
            crate::lookup_stats::auto_undone(conn, gallery_id, crate::now_ms())?;
        }
        crate::internal::unlinked(conn, gallery_id)?;
        crate::chain::forget(conn, gallery_id)?;
        // The folder name's tags gave way to the site's (meta::drop_folder_tags_after_match):
        // with no link left they come back.
        let folder: String = conn.query_row(
            "SELECT folder_name FROM galleries WHERE id=?1",
            [gallery_id],
            |r| r.get(0),
        )?;
        for (ns, name) in crate::meta::parse_folder_name(&folder).tags {
            crate::tags::add(conn, gallery_id, &ns, &name, crate::tags::SOURCE_IMPORTED)?;
        }
    }
    Ok(())
}

/// Every link a gallery is known under, as (url, site), oldest first.
pub fn sources(conn: &Connection, gallery_id: i64) -> Result<Vec<(String, String)>> {
    let mut st = conn.prepare_cached(
        "SELECT url, site FROM gallery_sources WHERE gallery_id=?1 ORDER BY added_at, url",
    )?;
    let rows = st.query_map([gallery_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
        r.get(0)
    })
    .ok()
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Remove a root and forget its galleries (their tags and progress go too).
pub fn remove_root(conn: &mut Connection, id: i64) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM galleries WHERE root_id=?1", [id])?;
    tx.execute("DELETE FROM dirs WHERE root_id=?1", [id])?;
    tx.execute("DELETE FROM roots WHERE id=?1", [id])?;
    tx.commit()?;
    Ok(())
}
