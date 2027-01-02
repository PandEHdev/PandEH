//! Comparing a gallery here with one on the site, page by page. The site's page
//! list names each page's image key (the first 10 hex digits of the file's
//! SHA-1) and original file name; each local page's file is fingerprinted the
//! same way. Identical files match by key; a page whose file differs (resampled,
//! re-saved) can still match by name. What is left over on either side is the
//! difference: an extra credits page here, a page added on the site.
//!
//! The page list is read one page of it at a time through the lookup queue (see
//! `step`), at the lookup's pace and within its daily allowance.

use crate::{recognize, SitePage};
use anyhow::Result;
use pandeh_core::rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

/// Pages of the site's list read at most for one comparison.
pub const MAX_LIST_PAGES: i64 = 30;

/// What the comparison found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub site_total: i64,
    pub local_total: i64,
    /// Pages whose files are identical on both sides.
    pub identical: i64,
    /// Pages with the same file name but a different file.
    pub same_name: i64,
    /// Pages here with no counterpart on the site: (page number, file name).
    pub only_here: Vec<(i64, String)>,
    /// Pages on the site with no counterpart here: (page number, file name).
    pub only_there: Vec<(i64, String)>,
    /// The site's list was longer than was read (MAX_LIST_PAGES).
    pub partial: bool,
}

/// Where a comparison stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Waiting for the lookup to read the site's list; pages read so far, and in all.
    Reading {
        read: i64,
        total: i64,
    },
    Done(Outcome),
    Failed(String),
}

fn base_name(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_lowercase()
}

/// Compare local pages (file name, SHA-1) with the site's.
pub fn compare(local: &[(String, Option<String>)], site: &[SitePage], site_total: i64) -> Outcome {
    let mut used = vec![false; site.len()];
    let mut out = Outcome {
        site_total,
        local_total: local.len() as i64,
        partial: (site.len() as i64) < site_total,
        ..Default::default()
    };
    let mut unmatched: Vec<usize> = Vec::new();
    for (i, (_, sha)) in local.iter().enumerate() {
        let key = sha.as_deref().map(|s| &s[..s.len().min(10)]);
        match key.and_then(|k| {
            site.iter()
                .enumerate()
                .position(|(j, p)| !used[j] && p.code == k)
        }) {
            Some(j) => {
                used[j] = true;
                out.identical += 1;
            }
            None => unmatched.push(i),
        }
    }
    for i in unmatched {
        let name = base_name(&local[i].0);
        match site
            .iter()
            .enumerate()
            .position(|(j, p)| !used[j] && !p.name.is_empty() && base_name(&p.name) == name)
        {
            Some(j) => {
                used[j] = true;
                out.same_name += 1;
            }
            None => out.only_here.push((
                i as i64 + 1,
                local[i]
                    .0
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&local[i].0)
                    .to_string(),
            )),
        }
    }
    out.only_there = site
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(p, _)| (p.page, p.name.clone()))
        .collect();
    out
}

fn outcome_json(o: &Outcome) -> Value {
    json!({"site_total": o.site_total, "local_total": o.local_total, "identical": o.identical, "same_name": o.same_name,
           "only_here": o.only_here, "only_there": o.only_there, "partial": o.partial})
}

fn outcome_from(v: &Value) -> Option<Outcome> {
    let list = |k: &str| -> Vec<(i64, String)> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| Some((p[0].as_i64()?, p[1].as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(Outcome {
        site_total: v["site_total"].as_i64()?,
        local_total: v["local_total"].as_i64()?,
        identical: v["identical"].as_i64()?,
        same_name: v["same_name"].as_i64().unwrap_or(0),
        only_here: list("only_here"),
        only_there: list("only_there"),
        partial: v["partial"].as_bool().unwrap_or(false),
    })
}

fn pages_json(pages: &[SitePage]) -> Value {
    Value::Array(
        pages
            .iter()
            .map(|p| json!([p.page, p.code, p.name]))
            .collect(),
    )
}

fn pages_from(v: &Value) -> Vec<SitePage> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some(SitePage {
                        page: p[0].as_i64()?,
                        code: p[1].as_str()?.to_string(),
                        name: p[2].as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Ask for a comparison of this gallery with the one at `url` (read when the lookup runs).
/// Returns false when no site PandEH knows has a page list at that link.
pub fn queue(conn: &Connection, gallery_id: i64, url: &str, now_ms: i64) -> Result<bool> {
    let Some((p, c)) = recognize(url) else {
        return Ok(false);
    };
    conn.execute(
        "INSERT INTO page_compare(gallery_id, url, site, state, next_p, site_pages, total, result, updated_at) VALUES (?1, ?2, ?3, 'pending', 0, '[]', 0, '', ?4)
         ON CONFLICT(gallery_id, url) DO UPDATE SET site=?3, state='pending', next_p=0, site_pages='[]', total=0, result='', updated_at=?4",
        params![gallery_id, c.url, p.site(), now_ms],
    )?;
    Ok(true)
}

/// Where the comparison of this gallery with `url` stands, if one was asked for.
pub fn status(conn: &Connection, gallery_id: i64, url: &str) -> Result<Option<Status>> {
    let Some((_, c)) = recognize(url) else {
        return Ok(None);
    };
    let row: Option<(String, String, i64, String)> = conn
        .query_row("SELECT state, site_pages, total, result FROM page_compare WHERE gallery_id=?1 AND url=?2", params![gallery_id, c.url], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    Ok(
        row.map(|(state, pages, total, result)| match state.as_str() {
            "done" => serde_json::from_str::<Value>(&result)
                .ok()
                .as_ref()
                .and_then(outcome_from)
                .map_or(Status::Failed("unreadable result".into()), Status::Done),
            "failed" => Status::Failed(result),
            _ => Status::Reading {
                read: serde_json::from_str::<Value>(&pages)
                    .ok()
                    .as_ref()
                    .map_or(0, |v| pages_from(v).len() as i64),
                total,
            },
        }),
    )
}

/// Comparisons waiting on this site.
pub(crate) fn waiting(conn: &Connection, site: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM page_compare WHERE site=?1 AND state='pending'",
        [site],
        |r| r.get(0),
    )?)
}

/// The next comparison to read for: (gallery, url, list page, pages so far).
pub(crate) fn next(
    conn: &Connection,
    site: &str,
) -> Result<Option<(i64, String, i64, Vec<SitePage>)>> {
    let row: Option<(i64, String, i64, String)> = conn
        .query_row(
            "SELECT gallery_id, url, next_p, site_pages FROM page_compare WHERE site=?1 AND state='pending' ORDER BY updated_at LIMIT 1",
            [site],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    Ok(row.map(|(g, url, p, pages)| {
        (
            g,
            url,
            p,
            serde_json::from_str::<Value>(&pages)
                .ok()
                .as_ref()
                .map(pages_from)
                .unwrap_or_default(),
        )
    }))
}

pub(crate) fn fail(
    conn: &Connection,
    gallery_id: i64,
    url: &str,
    why: &str,
    now_ms: i64,
) -> Result<()> {
    conn.execute("UPDATE page_compare SET state='failed', result=?3, updated_at=?4 WHERE gallery_id=?1 AND url=?2", params![gallery_id, url, why, now_ms])?;
    Ok(())
}

/// One more page of the site's list read: keep it, and when the list is complete
/// (or long enough), fingerprint the local pages and settle the comparison.
pub(crate) fn add(
    conn: &Connection,
    gallery_id: i64,
    url: &str,
    list_page: i64,
    mut pages: Vec<SitePage>,
    more: Vec<SitePage>,
    total: i64,
    now_ms: i64,
) -> Result<()> {
    let grew = !more.is_empty();
    for p in more {
        if !pages.iter().any(|q| q.page == p.page) {
            pages.push(p);
        }
    }
    pages.sort_by_key(|p| p.page);
    let complete = (pages.len() as i64) >= total || !grew || list_page + 1 >= MAX_LIST_PAGES;
    if !complete {
        conn.execute(
            "UPDATE page_compare SET next_p=?3, site_pages=?4, total=?5, updated_at=?6 WHERE gallery_id=?1 AND url=?2",
            params![gallery_id, url, list_page + 1, pages_json(&pages).to_string(), total, now_ms],
        )?;
        return Ok(());
    }
    let Some(local) = pandeh_core::filehash::page_sha1s(conn, gallery_id)? else {
        return fail(
            conn,
            gallery_id,
            url,
            "the gallery's files cannot be read right now (offline?)",
            now_ms,
        );
    };
    let o = compare(&local, &pages, total);
    pandeh_core::log::info(
        "lookup",
        format!("Compared gallery #{gallery_id} with {url}: {} identical, {} by name, {} only here, {} only there", o.identical, o.same_name, o.only_here.len(), o.only_there.len()),
    );
    conn.execute(
        "UPDATE page_compare SET state='done', site_pages=?3, total=?4, result=?5, updated_at=?6 WHERE gallery_id=?1 AND url=?2",
        params![gallery_id, url, pages_json(&pages).to_string(), total, outcome_json(&o).to_string(), now_ms],
    )?;
    Ok(())
}
