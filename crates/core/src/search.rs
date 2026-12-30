//! Search box syntax and its translation to SQL.
//!
//! `artist:name`, `-excluded`, `language:english`, `pages:>50`, `rating:>=4`,
//! `fav:yes`, `status:unread`, `tag:name` (any namespace), `has:link`, `comment:text`, `has:comment`,
//! `lookup:waiting|review|nomatch|failed|matched`, `source:exhentai` (where its
//! links point), `id:1234` (PandEH's own number for a gallery), `internal:skipped` (the program's
//! own tags, `peh:` for short), quoted values
//! (`artist:"two words"`), a trailing `*` for prefix matches, and free text
//! matched against titles.

use crate::tags::{normalize, NAMESPACES};
use rusqlite::types::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

impl Cmp {
    fn sql(self) -> &'static str {
        match self {
            Cmp::Lt => "<",
            Cmp::Le => "<=",
            Cmp::Eq => "=",
            Cmp::Ge => ">=",
            Cmp::Gt => ">",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookupState {
    /// Queued, not looked up yet (on any site).
    Waiting,
    /// Waiting for the user in Review.
    Review,
    /// Every site it was tried on found nothing, and none is still trying.
    NoMatch,
    /// Gave up after errors.
    Failed,
    /// Matched on a site.
    Matched,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Unread,
    Reading,
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Term {
    /// `namespace: None` matches the name in any namespace.
    Tag {
        namespace: Option<String>,
        name: String,
        prefix: bool,
    },
    Text(String),
    Pages(Cmp, i64),
    /// `id:1234`: the gallery with this number, which problem reports name it by.
    Number(i64),
    /// `size:` (yours) or `ssize:` (the site's, when known): bytes, typed in MB.
    Size {
        site: bool,
        cmp: Cmp,
        bytes: i64,
    },
    /// A rating compared with a value in hundredths (4.5 is 450): yours, the site's, or
    /// yours when there is one, else the site's.
    Rating(Rated, Cmp, i64),
    Favorite(bool),
    Status(Status),
    /// Member of the named collection.
    Collection(String),
    /// Your comment on it holds this text.
    Comment(String),
    /// You left a comment on it.
    HasComment,
    /// In the library folder with this name, or under a folder whose name starts with this.
    Folder(String),
    /// `has:link`: has a source link.
    HasLink,
    /// `lookup:review` and so on: where the gallery is in the online lookup.
    Lookup(LookupState),
    /// `source:exhentai`: a link points to that site (a known name, or any part of the address).
    Source(String),
    /// `internal:never looked up` and the like: a status marker worked out when searched (crate::status).
    Marker(crate::status::Marker),
    /// `/pattern/`: a regular expression on the shown title or the folder name (any case).
    TitlePattern(String),
    /// `artist:/pattern/`, `tag:/pattern/` (any namespace): on tag names.
    TagPattern {
        namespace: Option<String>,
        pattern: String,
    },
}

/// Whether the term being typed at the end of `q` is a `/pattern/` (open or closed): the
/// search box offers no tag suggestions for it.
pub fn typing_pattern(q: &str) -> bool {
    let Some(last) = tokens(q).pop() else {
        return false;
    };
    // Ended with a space after a finished term: a new term has begun.
    if q.ends_with(char::is_whitespace) && !last.ends_with(char::is_whitespace) {
        return false;
    }
    last.trim_start_matches('-').starts_with('/') || last.contains(":/")
}

/// The pattern inside `/…/`, when it is one and a valid regular expression. An invalid one
/// is searched as plain text instead (a title with slashes in it, say).
fn pattern_of(value: &str) -> Option<String> {
    let inner = value.strip_prefix('/')?.strip_suffix('/')?;
    if inner.is_empty() {
        return None;
    }
    regex::RegexBuilder::new(inner)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .ok()?;
    Some(inner.to_string())
}

/// The sites `source:` knows by name: (name, other spellings, address patterns for LIKE).
pub const SOURCES: &[(&str, &[&str], &[&str])] = &[
    ("exhentai", &["ex", "exh"], &["%exhentai.org/%"]),
    ("e-hentai", &["ehentai", "eh"], &["%e-hentai.org/%"]),
    ("chaika", &["pandachaika", "panda"], &["%chaika.moe/%"]),
    ("koakuma", &["schale"], &["%koakuma.moe/%", "%koakuma.si/%"]),
    ("hentainexus", &["nexus", "hn"], &["%hentainexus.com/%"]),
];

/// Address patterns for a `source:` value: a known site, or the value anywhere in the address.
fn source_patterns(value: &str) -> Vec<String> {
    let v = value.to_ascii_lowercase();
    match SOURCES
        .iter()
        .find(|(name, other, _)| *name == v || other.contains(&v.as_str()))
    {
        Some((_, _, pats)) => pats.iter().map(|p| p.to_string()).collect(),
        None => vec![format!("%{}%", like_escape(&v))],
    }
}

/// Galleries (aliased `g`) with a link matching any of `n` LIKE patterns (a `?` each, twice over).
fn source_sql(n: usize) -> String {
    let any = |col: &str| vec![format!(r"{col} LIKE ? ESCAPE '\'"); n].join(" OR ");
    format!(
        "(EXISTS (SELECT 1 FROM gallery_sources s WHERE s.gallery_id=g.id AND ({})) OR {})",
        any("s.url"),
        any("COALESCE(g.source_url, '')")
    )
}

/// Suggestions for a `source:` being typed in the search box (empty for anything else),
/// with how many galleries each finds.
pub fn suggest_sources(conn: &rusqlite::Connection, input: &str) -> Vec<crate::tags::Suggestion> {
    let Some(typed) = input
        .split_once(':')
        .filter(|(k, _)| k.eq_ignore_ascii_case("source"))
        .map(|(_, v)| v.to_ascii_lowercase())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, other, _) in SOURCES {
        if !(name.starts_with(typed.as_str())
            || other.iter().any(|o| o.starts_with(typed.as_str())))
        {
            continue;
        }
        let (sql, params) = conditions(&vec![(false, Term::Source(name.to_string()))]);
        let count: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM galleries g WHERE {}",
                    sql.join(" AND ")
                ),
                rusqlite::params_from_iter(params),
                |r| r.get(0),
            )
            .unwrap_or(0);
        out.push(crate::tags::Suggestion {
            namespace: "source".into(),
            name: name.to_string(),
            count,
        });
    }
    out
}

/// (negated, term)
pub type Terms = Vec<(bool, Term)>;

fn tokens(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    // Inside a /pattern/ (it may hold spaces and quotes), and whether the last was a backslash.
    let mut pattern = false;
    let mut escaped = false;
    for c in q.chars() {
        if pattern {
            cur.push(c);
            pattern = escaped || c != '/';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            // A pattern starts a term, or follows its namespace or a minus.
            '/' if !quoted && (cur.is_empty() || cur == "-" || cur.ends_with(':')) => {
                cur.push(c);
                pattern = true;
                escaped = false;
            }
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Which rating a `rating:` term compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rated {
    /// `rating:`: yours when you gave one, else the site's (what E-Hentai shows too).
    Any,
    /// `urating:`
    User,
    /// `srating:`
    Site,
}

/// Your rating when there is one, else the site's, for galleries aliased `g`.
pub const ANY_RATING: &str = "(CASE WHEN g.rating>0 THEN g.rating ELSE g.site_rating END)";

impl Rated {
    fn sql(self) -> &'static str {
        match self {
            Rated::Any => ANY_RATING,
            Rated::User => "g.rating",
            Rated::Site => "g.site_rating",
        }
    }
}

/// `rating:>=4.5` and the like: the comparison and the value in hundredths.
fn parse_rating(v: &str) -> Option<(Cmp, i64)> {
    let (cmp, n) = parse_cmp::<f64>(v)?;
    (n.is_finite() && (0.0..=5.0).contains(&n)).then(|| (cmp, (n * 100.0).round() as i64))
}

fn parse_cmp<T: std::str::FromStr>(v: &str) -> Option<(Cmp, T)> {
    let (cmp, rest) = if let Some(r) = v.strip_prefix(">=") {
        (Cmp::Ge, r)
    } else if let Some(r) = v.strip_prefix("<=") {
        (Cmp::Le, r)
    } else if let Some(r) = v.strip_prefix('>') {
        (Cmp::Gt, r)
    } else if let Some(r) = v.strip_prefix('<') {
        (Cmp::Lt, r)
    } else {
        (Cmp::Eq, v.strip_prefix('=').unwrap_or(v))
    };
    Some((cmp, rest.trim().parse().ok()?))
}

/// A size in a search (`size:>1.5`, `size:<500k`, `ssize:>=1g`): MB unless it ends in a
/// unit (k/kb, m/mb, g/gb, any case, the MiB kind that E-Hentai and Windows show).
fn parse_size(v: &str) -> Option<(Cmp, i64)> {
    let (cmp, text) = parse_cmp::<String>(v)?;
    let text = text.to_ascii_lowercase();
    let number_end = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(number_end);
    let scale: u64 = match unit.trim().trim_end_matches("ib").trim_end_matches('b') {
        "k" => 1 << 10,
        "" | "m" => 1 << 20,
        "g" => 1 << 30,
        _ => return None,
    };
    let n: f64 = number
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite() && *n >= 0.0)?;
    Some((cmp, (n * scale as f64) as i64))
}

pub fn parse(q: &str) -> Terms {
    let mut terms = Vec::new();
    for tok in tokens(q) {
        let (neg, body) = match tok.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest),
            _ => (false, tok.as_str()),
        };
        // A pattern on its own is for titles (it may hold a colon itself).
        if let Some(p) = pattern_of(body) {
            terms.push((neg, Term::TitlePattern(p)));
            continue;
        }
        // A pattern after a namespace (or tag:, any namespace) is for tag names.
        if let Some((key, value)) = body.split_once(':') {
            let ns = crate::tags::expand_namespace(&key.to_ascii_lowercase()).to_string();
            if let (Some(pattern), true) = (
                pattern_of(value),
                ns == "tag" || NAMESPACES.contains(&ns.as_str()),
            ) {
                terms.push((
                    neg,
                    Term::TagPattern {
                        namespace: (ns != "tag").then_some(ns),
                        pattern,
                    },
                ));
                continue;
            }
        }
        let term = match body.split_once(':') {
            Some((key, value)) if !value.is_empty() => {
                let key = crate::tags::expand_namespace(&key.to_ascii_lowercase()).to_string();
                let yes = !matches!(value.to_ascii_lowercase().as_str(), "no" | "false" | "0");
                match key.as_str() {
                    "pages" => parse_cmp(value).map(|(c, n)| Term::Pages(c, n)),
                    "id" => value.trim_start_matches('#').parse().ok().map(Term::Number),
                    "size" | "ssize" | "sitesize" => {
                        parse_size(value).map(|(cmp, bytes)| Term::Size {
                            site: key != "size",
                            cmp,
                            bytes,
                        })
                    }
                    "rating" => parse_rating(value).map(|(c, n)| Term::Rating(Rated::Any, c, n)),
                    "urating" | "userrating" | "myrating" => {
                        parse_rating(value).map(|(c, n)| Term::Rating(Rated::User, c, n))
                    }
                    "srating" | "siterating" => {
                        parse_rating(value).map(|(c, n)| Term::Rating(Rated::Site, c, n))
                    }
                    "fav" | "favorite" => Some(Term::Favorite(yes)),
                    "status" => match value.to_ascii_lowercase().as_str() {
                        "unread" => Some(Term::Status(Status::Unread)),
                        "reading" | "progress" | "inprogress" => {
                            Some(Term::Status(Status::Reading))
                        }
                        "finished" | "read" => Some(Term::Status(Status::Finished)),
                        _ => None,
                    },
                    "has" => match value.to_ascii_lowercase().as_str() {
                        "link" | "links" | "source" | "url" => Some(Term::HasLink),
                        "comment" | "comments" | "note" => Some(Term::HasComment),
                        _ => None,
                    },
                    "lookup" => match value.to_ascii_lowercase().as_str() {
                        "waiting" | "queued" | "pending" => {
                            Some(Term::Lookup(LookupState::Waiting))
                        }
                        "review" => Some(Term::Lookup(LookupState::Review)),
                        "nomatch" | "none" | "notfound" => Some(Term::Lookup(LookupState::NoMatch)),
                        "failed" | "error" => Some(Term::Lookup(LookupState::Failed)),
                        "matched" | "done" | "found" => Some(Term::Lookup(LookupState::Matched)),
                        _ => None,
                    },
                    "source" | "site" => Some(Term::Source(value.to_string())),
                    "collection" => Some(Term::Collection(value.to_string())),
                    "comment" | "note" => Some(Term::Comment(value.to_string())),
                    "folder" | "dir" | "in" => Some(Term::Folder(
                        value.replace('\\', "/").trim_matches('/').to_string(),
                    )),
                    // PandEH's own markers: the worked-out ones, and the stored ones
                    // typed with or without spaces ("internal:automatched" is "internal:auto matched").
                    "internal" => Some(match crate::status::Marker::from_typed(value) {
                        Some(s) => Term::Marker(s),
                        None => {
                            let key = crate::status::compact(value.trim_end_matches('*'));
                            let ns = crate::internal::NAMESPACE.to_string();
                            match crate::internal::ALL
                                .iter()
                                .find(|n| crate::status::compact(n) == key)
                            {
                                Some(name) => Term::Tag {
                                    namespace: Some(ns),
                                    name: name.to_string(),
                                    prefix: false,
                                },
                                None => tag_term(Some(ns), value),
                            }
                        }
                    }),
                    "tag" => Some(tag_term(None, value)),
                    ns if NAMESPACES.contains(&ns) => Some(tag_term(Some(ns.to_string()), value)),
                    _ => None,
                }
            }
            _ => None,
        };
        // Anything unrecognized (including titles with a colon) is free text.
        terms.push((neg, term.unwrap_or_else(|| Term::Text(body.to_string()))));
    }
    terms
}

fn tag_term(namespace: Option<String>, value: &str) -> Term {
    let (value, prefix) = match value.strip_suffix('*') {
        Some(v) => (v, true),
        None => (value, false),
    };
    Term::Tag {
        namespace,
        name: normalize(value),
        prefix,
    }
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Galleries (table `galleries`, unaliased) without a category tag.
pub const UNCATEGORIZED: &str =
    "id NOT IN (SELECT gt.gallery_id FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE t.namespace='category')";

const INBOX: &str = "g.root_id IN (SELECT id FROM roots WHERE role='inbox')";

/// SQL conditions (joined with AND) and their parameters, for galleries aliased `g`.
pub fn conditions(terms: &Terms) -> (Vec<String>, Vec<Value>) {
    let mut sql = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    // Plain ASCII words go to the full-text index as one query; everything else is a substring match.
    let mut fts: Vec<String> = Vec::new();
    for (neg, term) in terms {
        let not = if *neg { "NOT " } else { "" };
        match term {
            Term::Tag { namespace, name, prefix } => {
                let mut cond = Vec::new();
                if let Some(ns) = namespace {
                    cond.push("t.namespace=?".to_string());
                    params.push(Value::Text(ns.clone()));
                }
                if *prefix {
                    cond.push("t.name>=? AND t.name<?".to_string());
                    params.push(Value::Text(name.clone()));
                    params.push(Value::Text(format!("{name}\u{10FFFF}")));
                } else {
                    cond.push("t.name=?".to_string());
                    params.push(Value::Text(name.clone()));
                }
                // `category:uncategorized` (or a prefix of it): galleries with no category at all.
                let uncategorized = namespace.as_deref() == Some("category")
                    && !name.is_empty()
                    && (name == crate::styles::UNCATEGORIZED || (*prefix && crate::styles::UNCATEGORIZED.starts_with(name.as_str())));
                let none = if uncategorized { format!(" UNION SELECT id FROM galleries WHERE {UNCATEGORIZED}") } else { String::new() };
                sql.push(format!(
                    "g.id {not}IN (SELECT gt.gallery_id FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE {}{none})",
                    cond.join(" AND ")
                ));
            }
            Term::Text(text) => {
                let word = text.chars().all(|c| c.is_ascii_alphanumeric());
                if word && !*neg {
                    fts.push(format!("\"{text}\"*"));
                } else if word {
                    sql.push("g.id NOT IN (SELECT rowid FROM galleries_fts WHERE galleries_fts MATCH ?)".to_string());
                    params.push(Value::Text(format!("\"{text}\"*")));
                } else {
                    sql.push(format!("{not}(g.display_title LIKE ? ESCAPE '\\' OR g.folder_name LIKE ? ESCAPE '\\')"));
                    let pat = format!("%{}%", like_escape(text));
                    params.push(Value::Text(pat.clone()));
                    params.push(Value::Text(pat));
                }
            }
            Term::Pages(cmp, n) => {
                sql.push(format!("{not}(g.page_count {} ?)", cmp.sql()));
                params.push(Value::Integer(*n));
            }
            Term::Number(n) => {
                sql.push(format!("{not}(g.id = ?)"));
                params.push(Value::Integer(*n));
            }
            Term::Size { site, cmp, bytes } => {
                // The site's only where it is known.
                let col = if *site { "g.site_size > 0 AND g.site_size" } else { "g.size_bytes" };
                sql.push(format!("{not}({col} {} ?)", cmp.sql()));
                params.push(Value::Integer(*bytes));
            }
            Term::Rating(which, cmp, n) => {
                sql.push(format!("{not}({} {} ?)", which.sql(), cmp.sql()));
                params.push(Value::Real(*n as f64 / 100.0));
            }
            Term::Comment(text) => {
                // Anywhere in the comment, any case; % and _ typed are taken as themselves.
                sql.push(format!("g.user_comment {not}LIKE ? ESCAPE '\\'"));
                params.push(Value::Text(format!("%{}%", like_escape(text))));
            }
            Term::HasComment => sql.push(format!("g.user_comment {}", if *neg { "=''" } else { "<>''" })),
            Term::Collection(name) => {
                sql.push(format!(
                    "g.id {not}IN (SELECT ci.gallery_id FROM collection_items ci JOIN collections c ON c.id=ci.collection_id WHERE c.name=? COLLATE NOCASE)"
                ));
                params.push(Value::Text(name.clone()));
            }
            Term::Folder(name) => {
                sql.push(format!(
                    "{not}(g.root_id IN (SELECT id FROM roots WHERE name=? COLLATE NOCASE) OR g.path LIKE ? ESCAPE '\\' OR g.path LIKE ? ESCAPE '\\')"
                ));
                params.push(Value::Text(name.clone()));
                params.push(Value::Text(format!("{}%", like_escape(name))));
                params.push(Value::Text(format!("%/{}%", like_escape(name))));
            }
            Term::Source(value) => {
                let pats = source_patterns(value);
                sql.push(format!("{not}{}", source_sql(pats.len())));
                params.extend(pats.iter().chain(pats.iter()).map(|p| Value::Text(p.clone())));
            }
            Term::HasLink => sql.push(format!("{not}(g.source_url IS NOT NULL OR EXISTS (SELECT 1 FROM gallery_sources s WHERE s.gallery_id=g.id))")),
            Term::Lookup(state) => {
                let active = "('pending', 'identified', 'review', 'done')";
                sql.push(match state {
                    LookupState::Waiting => format!("g.id {not}IN (SELECT gallery_id FROM lookup_queue WHERE state IN ('pending', 'identified'))"),
                    LookupState::Review => format!("g.id {not}IN (SELECT gallery_id FROM lookup_queue WHERE state='review')"),
                    LookupState::Failed => format!("g.id {not}IN (SELECT gallery_id FROM lookup_queue WHERE state='failed')"),
                    LookupState::Matched => format!("g.id {not}IN (SELECT gallery_id FROM lookup_queue WHERE state='done')"),
                    LookupState::NoMatch => format!(
                        "g.id {not}IN (SELECT gallery_id FROM lookup_queue q WHERE state='none'
                           AND NOT EXISTS (SELECT 1 FROM lookup_queue o WHERE o.gallery_id=q.gallery_id AND o.state IN {active}))"
                    ),
                });
            }
            Term::Marker(s) => sql.push(format!("{not}({})", s.sql())),
            Term::TitlePattern(p) => {
                sql.push(format!("{not}(g.display_title REGEXP ? OR g.folder_name REGEXP ?)"));
                params.push(Value::Text(p.clone()));
                params.push(Value::Text(p.clone()));
            }
            Term::TagPattern { namespace, pattern } => {
                let ns = if namespace.is_some() { "t.namespace=? AND " } else { "" };
                sql.push(format!("g.id {not}IN (SELECT gt.gallery_id FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE {ns}t.name REGEXP ?)"));
                if let Some(n) = namespace {
                    params.push(Value::Text(n.clone()));
                }
                params.push(Value::Text(pattern.clone()));
            }
            Term::Favorite(yes) => sql.push(format!("{not}(g.favorite={})", *yes as i64)),
            Term::Status(status) => sql.push(match status {
                Status::Unread => format!("{not}(g.finished=0 AND (g.last_read_at IS NULL OR {INBOX}))"),
                Status::Reading => format!("{not}(g.finished=0 AND g.last_read_at IS NOT NULL AND NOT {INBOX})"),
                Status::Finished => format!("{not}(g.finished=1)"),
            }),
        }
    }
    if !fts.is_empty() {
        sql.push(
            "g.id IN (SELECT rowid FROM galleries_fts WHERE galleries_fts MATCH ?)".to_string(),
        );
        params.push(Value::Text(fts.join(" ")));
    }
    (sql, params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_syntax() {
        let t = parse(
            r#"artist:name -excluded language:english pages:>50 rating:>=4 "two words" artist:"some one" -female:big_thing tag:x* Re:Zero fav:yes status:unread"#,
        );
        let tag = |ns: Option<&str>, name: &str, prefix| Term::Tag {
            namespace: ns.map(String::from),
            name: name.into(),
            prefix,
        };
        assert_eq!(
            t,
            vec![
                (false, tag(Some("artist"), "name", false)),
                (true, Term::Text("excluded".into())),
                (false, tag(Some("language"), "english", false)),
                (false, Term::Pages(Cmp::Gt, 50)),
                (false, Term::Rating(Rated::Any, Cmp::Ge, 400)),
                (false, Term::Text("two words".into())),
                (false, tag(Some("artist"), "some one", false)),
                (true, tag(Some("female"), "big thing", false)),
                (false, tag(None, "x", true)),
                (false, Term::Text("Re:Zero".into())),
                (false, Term::Favorite(true)),
                (false, Term::Status(Status::Unread)),
            ]
        );
        assert_eq!(
            parse("pages:abc -"),
            vec![
                (false, Term::Text("pages:abc".into())),
                (false, Term::Text("-".into()))
            ]
        );
    }

    #[test]
    fn a_gallery_by_its_number() {
        assert_eq!(parse("id:1234"), vec![(false, Term::Number(1234))]);
        assert_eq!(parse("-id:#7"), vec![(true, Term::Number(7))]);
        assert_eq!(parse("id:abc"), vec![(false, Term::Text("id:abc".into()))]);
    }

    #[test]
    fn patterns_between_slashes() {
        let tag = |ns: Option<&str>, p: &str| Term::TagPattern {
            namespace: ns.map(String::from),
            pattern: p.into(),
        };
        assert_eq!(
            parse(
                r#"/^the (red|blue) .*book$/ f:/^big (breasts|ass)$/ -tag:/glass(es)?/ l:english"#
            ),
            vec![
                (false, Term::TitlePattern("^the (red|blue) .*book$".into())),
                (false, tag(Some("female"), "^big (breasts|ass)$")),
                (true, tag(None, "glass(es)?")),
                (
                    false,
                    Term::Tag {
                        namespace: Some("language".into()),
                        name: "english".into(),
                        prefix: false
                    }
                ),
            ]
        );
        // An escaped slash stays in the pattern; a colon inside a title pattern is fine.
        assert_eq!(
            parse(r"/fate\/stay/"),
            vec![(false, Term::TitlePattern(r"fate\/stay".into()))]
        );
        assert_eq!(
            parse("/re:zero/"),
            vec![(false, Term::TitlePattern("re:zero".into()))]
        );
        // Not a valid pattern, or slashes inside a word: plain text, as before.
        assert_eq!(
            parse("/(unclosed/"),
            vec![(false, Term::Text("/(unclosed/".into()))]
        );
        assert_eq!(
            parse("Fate/stay"),
            vec![(false, Term::Text("Fate/stay".into()))]
        );
        assert!(
            typing_pattern("artist:akane /summer ni")
                && typing_pattern("f:/^big")
                && typing_pattern("-/x/")
        );
        assert!(
            !typing_pattern("/summer/ ")
                && !typing_pattern("artist:ak")
                && !typing_pattern("Fate/stay")
        );
        // The wildcard is untouched.
        assert_eq!(
            parse("artist:ak*"),
            vec![(
                false,
                Term::Tag {
                    namespace: Some("artist".into()),
                    name: "ak".into(),
                    prefix: true
                }
            )]
        );
    }

    #[test]
    fn internal_markers_are_typed_with_or_without_spaces() {
        use crate::status::Marker;
        for q in [
            "peh:lookupreview",
            "peh:lookup_review",
            r#"peh:"lookup review""#,
            "internal:LookupReview",
            "peh:lookup_review",
        ] {
            assert_eq!(
                parse(q),
                vec![(false, Term::Marker(Marker::LookupReview))],
                "{q}"
            );
        }
        assert_eq!(
            parse("-peh:neverlookedup"),
            vec![(true, Term::Marker(Marker::NeverLookedUp))]
        );
        let stored = |name: &str| Term::Tag {
            namespace: Some("internal".into()),
            name: name.into(),
            prefix: false,
        };
        assert_eq!(
            parse("peh:automatched"),
            vec![(false, stored("auto matched"))]
        );
        assert_eq!(
            parse("peh:auto_matched"),
            vec![(false, stored("auto matched"))]
        );
    }
}
