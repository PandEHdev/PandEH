//! Gallery groups: copies of one gallery that are not duplicates of each other (a
//! translation and the original, two translators' versions, a decensored edition), shown as
//! one in the library. Nothing is moved or deleted, and each copy keeps its own rating,
//! tags and reading place.
//!
//! Which copy stands for the group (and so opens) is worked out each time the library is
//! listed, by the ranking in Settings or by the group's own order, so a language read by a
//! lookup counts at once.

use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Created when the database is opened rather than as a migration, so an older PandEH still
/// opens it. `gallery_group_not`: pairs the user said are not the same gallery.
pub const TABLES: &str = "
CREATE TABLE IF NOT EXISTS gallery_groups(
  id INTEGER PRIMARY KEY,
  own_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS gallery_group_items(
  gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE,
  group_id INTEGER NOT NULL REFERENCES gallery_groups(id) ON DELETE CASCADE,
  position INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS gallery_group_items_group ON gallery_group_items(group_id);
CREATE TABLE IF NOT EXISTS gallery_group_not(a INTEGER NOT NULL, b INTEGER NOT NULL, PRIMARY KEY(a, b)) WITHOUT ROWID;
";

/// The namespace a translator set by hand is kept in, as a tag.
pub const TRANSLATOR: &str = "translator";

// ---- The ranking ----------------------------------------------------------------------

/// One line of the ranking: the copies it is true of come before the others.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    /// "english". A copy with no language tag counts as Japanese, as on E-Hentai.
    Language(String),
    Translator(String),
    Uncensored,
    Colorized,
    BlackAndWhite,
    /// Not tagged "already uploaded" by the site.
    FirstUpload,
    MostPages,
    Biggest,
}

impl Rule {
    /// Those without a name of their own to fill in.
    pub const PLAIN: [Rule; 6] = [
        Rule::Uncensored,
        Rule::Colorized,
        Rule::BlackAndWhite,
        Rule::FirstUpload,
        Rule::MostPages,
        Rule::Biggest,
    ];

    pub fn label(&self) -> String {
        match self {
            Rule::Language(l) => capitalized(l),
            Rule::Translator(t) => format!("Translated by {t}"),
            Rule::Uncensored => "Uncensored or decensored".into(),
            Rule::Colorized => "Colorized".into(),
            Rule::BlackAndWhite => "Black and white".into(),
            Rule::FirstUpload => "Not already uploaded".into(),
            Rule::MostPages => "The most pages".into(),
            Rule::Biggest => "The biggest files".into(),
        }
    }

    fn to_line(&self) -> String {
        match self {
            Rule::Language(l) => format!("language:{l}"),
            Rule::Translator(t) => format!("translator:{t}"),
            Rule::Uncensored => "uncensored".into(),
            Rule::Colorized => "colorized".into(),
            Rule::BlackAndWhite => "black and white".into(),
            Rule::FirstUpload => "first upload".into(),
            Rule::MostPages => "most pages".into(),
            Rule::Biggest => "biggest".into(),
        }
    }

    fn from_line(line: &str) -> Option<Rule> {
        let line = line.trim();
        match line.split_once(':') {
            Some((_, name)) if name.trim().is_empty() => None,
            Some(("language", l)) => Some(Rule::Language(l.trim().to_lowercase())),
            Some(("translator", t)) => Some(Rule::Translator(t.trim().to_string())),
            _ => Rule::PLAIN.into_iter().find(|r| r.to_line() == line),
        }
    }

    /// Lower comes first.
    fn key(&self, c: &Copy) -> i64 {
        let is = |yes: bool| !yes as i64;
        match self {
            Rule::Language(l) => is(c.languages.contains(l)),
            Rule::Translator(t) => is(c.translator.as_ref().is_some_and(|x| same_name(x, t))),
            Rule::Uncensored => is(c
                .editions
                .iter()
                .any(|e| *e == "decensored" || *e == "uncensored")),
            Rule::Colorized => is(c.editions.contains(&"colorized")),
            Rule::BlackAndWhite => is(!c.editions.contains(&"colorized")),
            Rule::FirstUpload => is(!c.already_uploaded),
            Rule::MostPages => -c.pages,
            Rule::Biggest => -c.size,
        }
    }
}

pub fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn same_name(a: &str, b: &str) -> bool {
    let plain = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    plain(a) == plain(b)
}

/// The ranking every group goes by that has no order of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranking(pub Vec<Rule>);

impl Default for Ranking {
    fn default() -> Self {
        Ranking(vec![
            Rule::Language("english".into()),
            Rule::Language("japanese".into()),
            Rule::Uncensored,
            Rule::MostPages,
        ])
    }
}

impl Ranking {
    pub const SETTING: &'static str = "group_ranking";

    /// One rule a line, the first the most important.
    pub fn parse(s: &str) -> Ranking {
        let mut rules: Vec<Rule> = Vec::new();
        for r in s.lines().filter_map(Rule::from_line) {
            if !rules.contains(&r) {
                rules.push(r);
            }
        }
        Ranking(rules)
    }

    pub fn to_setting(&self) -> String {
        let lines: Vec<String> = self.0.iter().map(Rule::to_line).collect();
        lines.join("\n")
    }

    pub fn load(conn: &Connection) -> Ranking {
        crate::db::get_setting(conn, Self::SETTING)
            .map_or_else(Ranking::default, |s| Ranking::parse(&s))
    }

    /// Best first. What the rules leave equal goes by most pages, then the first added.
    fn sort(&self, copies: &mut [&Copy]) {
        copies.sort_by_cached_key(|c| {
            let keys: Vec<i64> = self.0.iter().map(|r| r.key(c)).collect();
            (c.queued, keys, -c.pages, c.id)
        });
    }

    /// The first rule that puts `a` before `b`, for saying why it came first.
    pub fn why(&self, a: &Copy, b: &Copy) -> Option<&Rule> {
        self.0.iter().find(|r| r.key(a) != r.key(b))
    }
}

// ---- What the ranking looks at ----------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copy {
    pub id: i64,
    /// Lowercase; "japanese" when it has no language tag.
    pub languages: Vec<String>,
    pub translator: Option<String>,
    /// The translator was set by hand, not read from the name.
    pub translator_set: bool,
    pub editions: Vec<&'static str>,
    pub already_uploaded: bool,
    pub pages: i64,
    pub size: i64,
    /// In the delete queue: after every copy that isn't.
    pub queued: bool,
}

impl Copy {
    /// "English · translated by X · decensored".
    pub fn describe(&self) -> String {
        let mut out: Vec<String> = self.languages.iter().map(|l| capitalized(l)).collect();
        out.extend(self.translator.iter().map(|t| format!("translated by {t}")));
        out.extend(self.editions.iter().map(|e| e.to_string()));
        out.join(" · ")
    }
}

/// These galleries (SQL giving their ids), as the ranking sees them; missing ones left out.
fn copies_where(conn: &Connection, ids: &str) -> Result<HashMap<i64, Copy>> {
    let mut out: HashMap<i64, Copy> = HashMap::new();
    let mut st = conn.prepare(&format!(
        "SELECT g.id, g.folder_name, g.display_title, g.site_title, g.page_count, g.size_bytes,
                EXISTS(SELECT 1 FROM delete_queue q WHERE q.gallery_id=g.id)
           FROM galleries g WHERE g.missing=0 AND g.id IN ({ids})"
    ))?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let (name, title): (String, String) = (r.get(1)?, r.get(2)?);
        let site: Option<String> = r.get(3)?;
        let site = site.unwrap_or_default();
        let mut editions = crate::meta::editions_in(&name);
        editions.extend(crate::meta::editions_in(&title));
        editions.sort_unstable();
        editions.dedup();
        out.insert(
            id,
            Copy {
                id,
                translator: crate::meta::translator_in(&name)
                    .or_else(|| crate::meta::translator_in(&site)),
                editions,
                pages: r.get(4)?,
                size: r.get(5)?,
                queued: r.get(6)?,
                ..Default::default()
            },
        );
    }
    let mut st = conn.prepare(&format!(
        "SELECT gt.gallery_id, t.namespace, t.name FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id
          WHERE gt.gallery_id IN ({ids}) AND (t.namespace IN ('language', '{TRANSLATOR}') OR (t.namespace='other' AND t.name='already uploaded'))
          ORDER BY t.name"
    ))?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let Some(c) = out.get_mut(&r.get::<_, i64>(0)?) else {
            continue;
        };
        let (space, name): (String, String) = (r.get(1)?, r.get(2)?);
        match space.as_str() {
            "language" => {
                let name = name.to_lowercase();
                if !matches!(name.as_str(), "translated" | "rewrite" | "text cleaned") {
                    c.languages.push(name);
                }
            }
            TRANSLATOR => {
                c.translator = Some(name);
                c.translator_set = true;
            }
            _ => c.already_uploaded = true,
        }
    }
    for c in out.values_mut().filter(|c| c.languages.is_empty()) {
        c.languages.push("japanese".into());
    }
    Ok(out)
}

fn list_sql(ids: &[i64]) -> String {
    let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
    ids.join(",")
}

/// These galleries as the ranking sees them, in the order given.
pub fn copies(conn: &Connection, ids: &[i64]) -> Result<Vec<Copy>> {
    let mut by = copies_where(conn, &list_sql(ids))?;
    Ok(ids.iter().filter_map(|id| by.remove(id)).collect())
}

// ---- The groups -------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: i64,
    /// Ranked by hand, whatever the ranking in Settings says.
    pub own_order: bool,
    /// Those on disk, the one that opens first.
    pub copies: Vec<Copy>,
}

impl Group {
    pub fn ids(&self) -> Vec<i64> {
        self.copies.iter().map(|c| c.id).collect()
    }
}

/// Every group with two or more copies on disk, newest group first.
pub fn list(conn: &Connection) -> Result<Vec<Group>> {
    let mut st = conn.prepare_cached(
        "SELECT i.group_id, g.own_order, i.gallery_id FROM gallery_group_items i JOIN gallery_groups g ON g.id=i.group_id
          ORDER BY i.group_id DESC, i.position, i.gallery_id",
    )?;
    let rows: Vec<(i64, bool, i64)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut facts = copies_where(conn, "SELECT gallery_id FROM gallery_group_items")?;
    let ranking = Ranking::load(conn);
    let mut out: Vec<Group> = Vec::new();
    for (id, own_order, gid) in rows {
        let Some(copy) = facts.remove(&gid) else {
            continue;
        };
        match out.last_mut().filter(|g| g.id == id) {
            Some(g) => g.copies.push(copy),
            None => out.push(Group {
                id,
                own_order,
                copies: vec![copy],
            }),
        }
    }
    out.retain(|g| g.copies.len() > 1);
    for g in &mut out {
        if g.own_order {
            g.copies.sort_by_key(|c| c.queued);
        } else {
            g.copies = ranked(&ranking, &g.copies);
        }
    }
    Ok(out)
}

fn ranked(ranking: &Ranking, copies: &[Copy]) -> Vec<Copy> {
    let mut order: Vec<&Copy> = copies.iter().collect();
    ranking.sort(&mut order);
    order.into_iter().cloned().collect()
}

/// These galleries, best first by the ranking in Settings.
pub fn rank(conn: &Connection, ids: &[i64]) -> Result<Vec<i64>> {
    let copies = copies(conn, ids)?;
    let best = ranked(&Ranking::load(conn), &copies);
    Ok(best.into_iter().map(|c| c.id).collect())
}

/// The copies of a listing that stand aside: of each group, all listed but the best of those
/// listed. So a search only one copy matches still shows that copy.
pub fn aside(conn: &Connection, listed: impl Iterator<Item = i64>) -> Result<HashSet<i64>> {
    let groups = list(conn)?;
    if groups.is_empty() {
        return Ok(HashSet::new());
    }
    let member: HashSet<i64> = groups.iter().flat_map(Group::ids).collect();
    let listed: HashSet<i64> = listed.filter(|id| member.contains(id)).collect();
    Ok(groups
        .iter()
        .flat_map(|g| {
            let shown = g.copies.iter().map(|c| c.id);
            shown.filter(|id| listed.contains(id)).skip(1)
        })
        .collect())
}

/// Every pair of galleries in one group, the lower number first.
pub fn pairs(conn: &Connection) -> Result<HashSet<(i64, i64)>> {
    let mut st = conn.prepare_cached(
        "SELECT a.gallery_id, b.gallery_id FROM gallery_group_items a JOIN gallery_group_items b
             ON b.group_id=a.group_id AND b.gallery_id>a.gallery_id",
    )?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Whether all of these are in one group.
pub fn together(conn: &Connection, ids: &[i64]) -> Result<bool> {
    let mut group = None;
    for &id in ids {
        match (group_of(conn, id)?, group) {
            (None, _) => return Ok(false),
            (Some(g), Some(first)) if g != first => return Ok(false),
            (g, _) => group = g,
        }
    }
    Ok(group.is_some())
}

fn group_of(conn: &Connection, gid: i64) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT group_id FROM gallery_group_items WHERE gallery_id=?1")?
        .query_row([gid], |r| r.get(0))
        .optional()?)
}

// ---- Changing them ----------------------------------------------------------------------

/// A group as it is kept for undo: its members in their order.
fn kept(conn: &Connection, group: i64) -> Result<Value> {
    let (own, at): (bool, i64) = conn.query_row(
        "SELECT own_order, created_at FROM gallery_groups WHERE id=?1",
        [group],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(json!({ "own": own, "at": at, "items": members(conn, group)? }))
}

fn members(conn: &Connection, group: i64) -> Result<Vec<i64>> {
    let mut st = conn.prepare_cached(
        "SELECT gallery_id FROM gallery_group_items WHERE group_id=?1 ORDER BY position, gallery_id",
    )?;
    let rows = st.query_map([group], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Make a change to the groups of these galleries, kept for undo with those groups whole.
fn change(
    conn: &Connection,
    summary: &str,
    ids: &[i64],
    f: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    let own = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let mut touched: BTreeSet<i64> = ids.iter().copied().collect();
    let mut groups = BTreeSet::new();
    for &id in ids {
        groups.extend(group_of(conn, id)?);
    }
    let mut before = Vec::new();
    for &g in &groups {
        touched.extend(members(conn, g)?);
        before.push(kept(conn, g)?);
    }
    let touched: Vec<i64> = touched.into_iter().collect();
    let undo = json!({ "gallery_groups": { "touched": touched, "before": before } });
    crate::history::record_groups(conn, summary, &touched, undo)?;
    f(conn)?;
    prune(conn)?;
    if let Some(tx) = own {
        tx.commit()?;
    }
    Ok(())
}

/// Groups with fewer than two members left are none.
fn prune(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM gallery_groups WHERE id NOT IN (SELECT group_id FROM gallery_group_items GROUP BY group_id HAVING COUNT(*)>1)",
        [],
    )?;
    Ok(())
}

fn put(conn: &Connection, own: bool, at: i64, ids: &[i64]) -> Result<()> {
    for id in ids {
        conn.execute("DELETE FROM gallery_group_items WHERE gallery_id=?1", [id])?;
    }
    conn.execute(
        "INSERT INTO gallery_groups(own_order, created_at) VALUES (?1, ?2)",
        params![own, at],
    )?;
    let group = conn.last_insert_rowid();
    for (i, id) in ids.iter().enumerate() {
        // One gone from the library since stays out of it.
        conn.execute(
            "INSERT INTO gallery_group_items(gallery_id, group_id, position) SELECT id, ?2, ?3 FROM galleries WHERE id=?1",
            params![id, group, i as i64],
        )?;
    }
    Ok(())
}

/// Group these galleries, with whatever they were grouped with already. `first`: ranked by
/// hand, with that one first. An order one of their groups had is otherwise kept, the new ones
/// after it.
pub fn group(conn: &Connection, ids: &[i64], first: Option<i64>) -> Result<()> {
    let mut all: Vec<i64> = Vec::new();
    let mut add = |id: i64| {
        if !all.contains(&id) {
            all.push(id);
        }
    };
    let mut ordered = false;
    let groups: BTreeSet<i64> = {
        let found: Result<Vec<Option<i64>>> = ids.iter().map(|&id| group_of(conn, id)).collect();
        found?.into_iter().flatten().collect()
    };
    for &g in &groups {
        let own: bool = conn.query_row(
            "SELECT own_order FROM gallery_groups WHERE id=?1",
            [g],
            |r| r.get(0),
        )?;
        if own {
            ordered = true;
            members(conn, g)?.into_iter().for_each(&mut add);
        }
    }
    let mut rest = ids.to_vec();
    for &g in &groups {
        rest.extend(members(conn, g)?);
    }
    rest.sort_unstable();
    rest.dedup();
    rank(conn, &rest)?.into_iter().for_each(&mut add);
    // Not on disk now: after the others.
    rest.into_iter().for_each(&mut add);
    if all.len() < 2 {
        bail!("a group takes two galleries or more");
    }
    if let Some(at) = first.and_then(|f| all.iter().position(|id| *id == f)) {
        all[..=at].rotate_right(1);
        ordered = true;
    }
    let summary = format!("Grouped: {}", crate::history::names(conn, &all));
    change(conn, &summary, &all, |c| {
        put(c, ordered, crate::now_ms(), &all)
    })
}

/// Take the whole group of each of these apart.
pub fn ungroup(conn: &Connection, ids: &[i64]) -> Result<()> {
    let mut groups = BTreeSet::new();
    for &id in ids {
        groups.extend(group_of(conn, id)?);
    }
    for g in groups {
        let of = members(conn, g)?;
        let summary = format!("Ungrouped: {}", crate::history::names(conn, &of));
        change(conn, &summary, &of, |c| {
            c.execute("DELETE FROM gallery_group_items WHERE group_id=?1", [g])?;
            Ok(())
        })?;
    }
    Ok(())
}

/// Take one copy out of its group.
pub fn take_out(conn: &Connection, gid: i64) -> Result<()> {
    let summary = format!(
        "Taken out of its group: {}",
        crate::history::names(conn, &[gid])
    );
    change(conn, &summary, &[gid], |c| {
        c.execute("DELETE FROM gallery_group_items WHERE gallery_id=?1", [gid])?;
        Ok(())
    })
}

/// Rank a group by hand: its copies in this order (any not named after them). None: by the
/// ranking in Settings again.
pub fn set_order(conn: &Connection, group: i64, order: Option<&[i64]>) -> Result<()> {
    let of = members(conn, group)?;
    if of.is_empty() {
        bail!("that group is gone");
    }
    let what = match order {
        Some(_) => "Group ranked by hand",
        None => "Group ranked as Settings say",
    };
    let summary = format!("{what}: {}", crate::history::names(conn, &of));
    change(conn, &summary, &of, |c| {
        c.execute(
            "UPDATE gallery_groups SET own_order=?2 WHERE id=?1",
            params![group, order.is_some()],
        )?;
        let order = order.unwrap_or_default();
        let named = order.iter().filter(|id| of.contains(id));
        let rest = of.iter().filter(|id| !order.contains(id));
        for (i, id) in named.chain(rest).enumerate() {
            c.execute(
                "UPDATE gallery_group_items SET position=?2 WHERE gallery_id=?1",
                params![id, i as i64],
            )?;
        }
        Ok(())
    })
}

/// A copy takes another's place (a newer version, or the one of two duplicates kept): in its
/// group too, unless it is in one already. Whether it did, for `give_back`.
pub(crate) fn take_place(conn: &Connection, old: i64, new: i64) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE gallery_group_items SET gallery_id=?2
          WHERE gallery_id=?1 AND NOT EXISTS(SELECT 1 FROM gallery_group_items WHERE gallery_id=?2)",
        params![old, new],
    )? > 0)
}

/// Undo `take_place`, while the older copy is still in the library.
pub(crate) fn give_back(conn: &Connection, old: i64, new: i64) -> Result<()> {
    conn.execute(
        "UPDATE gallery_group_items SET gallery_id=?1 WHERE gallery_id=?2 AND EXISTS(SELECT 1 FROM galleries WHERE id=?1)
            AND NOT EXISTS(SELECT 1 FROM gallery_group_items WHERE gallery_id=?1)",
        params![old, new],
    )?;
    Ok(())
}

/// A group from a library export: of the galleries in no group here yet.
pub(crate) fn import(conn: &Connection, ids: &[i64], own: bool) -> Result<()> {
    let mut free: Vec<i64> = Vec::new();
    for &id in ids {
        if group_of(conn, id)?.is_none() && !free.contains(&id) {
            free.push(id);
        }
    }
    if free.len() > 1 {
        put(conn, own, crate::now_ms(), &free)?;
    }
    Ok(())
}

/// Undo a change made here (history::undo): the groups those galleries were in, back whole.
pub(crate) fn put_back(conn: &Connection, v: &Value) -> Result<()> {
    let ints = |v: &Value| -> Vec<i64> {
        let list = v.as_array().into_iter().flatten();
        list.filter_map(Value::as_i64).collect()
    };
    for id in ints(&v["touched"]) {
        conn.execute("DELETE FROM gallery_group_items WHERE gallery_id=?1", [id])?;
    }
    for g in v["before"].as_array().into_iter().flatten() {
        let own = g["own"].as_bool().unwrap_or(false);
        put(conn, own, g["at"].as_i64().unwrap_or(0), &ints(&g["items"]))?;
    }
    for p in v["not"].as_array().into_iter().flatten() {
        conn.execute(
            "DELETE FROM gallery_group_not WHERE a=?1 AND b=?2",
            params![p[0].as_i64(), p[1].as_i64()],
        )?;
    }
    prune(conn)
}

// ---- Suggestions ------------------------------------------------------------------------

/// Set by hand who translated a gallery; empty, its name says again. Kept as a tag.
pub fn set_translator(conn: &Connection, gid: i64, name: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id IN (SELECT id FROM tags WHERE namespace=?2)",
        params![gid, TRANSLATOR],
    )?;
    if !name.trim().is_empty() {
        crate::tags::add(conn, gid, TRANSLATOR, name.trim(), crate::tags::SOURCE_USER)?;
    }
    Ok(())
}

/// Not the same gallery: never suggested together again. `one`: only that one isn't what the
/// others are.
pub fn not_the_same(conn: &Connection, ids: &[i64], one: Option<i64>) -> Result<()> {
    let known = apart(conn)?;
    let mut new = Vec::new();
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            let pair = (*a.min(b), *a.max(b));
            let meant = one.is_none_or(|o| o == *a || o == *b);
            if meant && !known.contains(&pair) {
                new.push(json!([pair.0, pair.1]));
            }
        }
    }
    let summary = format!("Not to be grouped: {}", crate::history::names(conn, ids));
    let undo = json!({ "gallery_groups": { "not": new } });
    crate::history::record_groups(conn, &summary, ids, undo)?;
    for p in &new {
        conn.execute(
            "INSERT OR IGNORE INTO gallery_group_not(a, b) VALUES (?1, ?2)",
            params![p[0].as_i64(), p[1].as_i64()],
        )?;
    }
    Ok(())
}

fn apart(conn: &Connection) -> Result<HashSet<(i64, i64)>> {
    let mut st = conn.prepare_cached("SELECT a, b FROM gallery_group_not")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A title's letters and digits, the bracketed parts left out: what copies of one gallery
/// have in common. Site titles give the translated title after a "|": each is one.
fn title_keys(title: &str, keys: &mut Vec<String>) {
    let name = crate::meta::name_parts(title).title;
    for part in name.split(['|', '｜']) {
        let key: String = part
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        // Two or three letters say nothing; as many characters of Japanese can be a title.
        if key.len() >= 6 && !keys.contains(&key) {
            keys.push(key);
        }
    }
}

/// The smaller of two copies has at least this share of the other's pages: a translator's
/// credits come and go, but a chapter is not a copy of the whole book.
const PAGES_ALIKE: f64 = 0.7;
/// A title this many galleries of the library have is no title ("Fanbox").
const COMMON_TITLE: usize = 40;

/// Galleries that look like versions of one another worth grouping: the same title (in any of
/// its forms) by the same artist or circle, about as many pages, and another language,
/// translator or edition. Two of the same in all three are for Duplicate galleries. Hidden
/// ones, ones marked for deletion and what the user turned down are left out.
pub fn suggest(conn: &Connection) -> Result<Vec<Vec<Copy>>> {
    let here = format!(
        "SELECT id FROM galleries WHERE missing=0 AND id NOT IN ({}) AND id NOT IN (SELECT gallery_id FROM delete_queue)",
        crate::internal::HIDDEN_IDS
    );
    let copies = copies_where(conn, &here)?;
    let mut makers: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut st = conn.prepare("SELECT gt.gallery_id, t.id FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE t.namespace IN ('artist', 'group')")?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
        let (gid, tag) = row?;
        makers.entry(gid).or_default().insert(tag);
    }
    let mut by_title: HashMap<String, Vec<i64>> = HashMap::new();
    let mut st = conn.prepare("SELECT id, display_title, folder_name, site_title, site_title_jpn FROM galleries WHERE missing=0")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        if !copies.contains_key(&id) || !makers.contains_key(&id) {
            continue;
        }
        let mut keys = Vec::new();
        for i in 1..=4 {
            if let Some(t) = r.get::<_, Option<String>>(i)? {
                title_keys(&t, &mut keys);
            }
        }
        for k in keys {
            by_title.entry(k).or_default().push(id);
        }
    }
    let (apart, grouped) = (apart(conn)?, pairs(conn)?);
    // Each gallery's set, joined pair by pair.
    let mut set_of: HashMap<i64, i64> = HashMap::new();
    fn root(set_of: &HashMap<i64, i64>, mut id: i64) -> i64 {
        while let Some(&up) = set_of.get(&id).filter(|up| **up != id) {
            id = up;
        }
        id
    }
    let mut found: BTreeSet<i64> = BTreeSet::new();
    for ids in by_title.values().filter(|v| v.len() <= COMMON_TITLE) {
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                let pair = (*a.min(b), *a.max(b));
                let (ca, cb) = (&copies[a], &copies[b]);
                let (few, many) = (ca.pages.min(cb.pages), ca.pages.max(cb.pages));
                if a == b
                    || apart.contains(&pair)
                    || grouped.contains(&pair)
                    || (few as f64) < PAGES_ALIKE * many as f64
                    || makers[a].is_disjoint(&makers[b])
                    || !differ(ca, cb)
                {
                    continue;
                }
                let (ra, rb) = (root(&set_of, *a), root(&set_of, *b));
                set_of.insert(ra.max(rb), ra.min(rb));
                set_of.entry(ra.min(rb)).or_insert(ra.min(rb));
                found.extend([*a, *b]);
            }
        }
    }
    // A group already made comes whole, so that adding to it says what it is added to.
    let mut sets: HashMap<i64, BTreeSet<i64>> = HashMap::new();
    for id in found {
        let set = sets.entry(root(&set_of, id)).or_default();
        set.insert(id);
        for &(a, b) in grouped.iter().filter(|p| p.0 == id || p.1 == id) {
            set.extend([a, b].into_iter().filter(|x| copies.contains_key(x)));
        }
    }
    let ranking = Ranking::load(conn);
    let mut out: Vec<Vec<Copy>> = sets
        .into_values()
        .map(|ids| {
            let these: Vec<Copy> = ids.iter().map(|id| copies[id].clone()).collect();
            ranked(&ranking, &these)
        })
        .collect();
    out.sort_by_key(|s| s.iter().map(|c| c.id).min());
    Ok(out)
}

fn differ(a: &Copy, b: &Copy) -> bool {
    let translators = match (&a.translator, &b.translator) {
        (Some(x), Some(y)) => !same_name(x, y),
        _ => false,
    };
    a.languages != b.languages || a.editions != b.editions || translators
}
