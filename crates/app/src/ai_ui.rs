//! The AI check view (top bar, in place of the library): a language model goes through
//! what is waiting for your decision, in the workflow's order, and suggests one for each:
//! the lookup's Review list (which result is it), then galleries no site found (a better
//! name to search by), then the Dupe Checker's duplicate galleries (which copy to keep, or
//! not duplicates). Nothing changes until a suggestion is accepted (one by one, or all
//! above a confidence), and every accepted one is in Tools → Undo like a decision made by
//! hand.

use crate::keys::Choice;
use crate::lookup_ui::Decision;
use crate::widgets::count;
use crate::App;
use eframe::egui::{self, Color32};
use pandeh_core::rusqlite::Connection;
use pandeh_lookup::llm::{self, Endpoint, Suggestion};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TASK_REVIEW: &str = "review";

/// The steps, in the workflow's order.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Review,
    NotFound,
    Dupes,
}

impl Step {
    const ALL: [Step; 3] = [Step::Review, Step::NotFound, Step::Dupes];
    fn task(self) -> &'static str {
        match self {
            Step::Review => TASK_REVIEW,
            Step::NotFound => llm::TASK_NOT_FOUND,
            Step::Dupes => llm::TASK_DUPES,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Step::Review => "1. Lookup review",
            Step::NotFound => "2. Not found",
            Step::Dupes => "3. Duplicate galleries",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Step::Review => "Which of the search results is your gallery, or none of them",
            Step::NotFound => "Galleries no site found: a cleaner name to search by (the next search's results come back through Review)",
            Step::Dupes => "The Dupe Checker's duplicate galleries: which copy to keep, or not duplicates. Last on purpose: the earlier steps link more galleries, and linked copies can be told apart by the site's version history",
        }
    }
    /// The two kinds of answer, for Show.
    fn kinds(self) -> (&'static str, &'static str) {
        match self {
            Step::Review => ("A result picked", "None of the results"),
            Step::NotFound => ("A new name", "No better name"),
            Step::Dupes => ("Keep one", "Not duplicates"),
        }
    }
}

/// Which suggestions the list shows.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Show {
    /// Waiting for you.
    #[default]
    Waiting,
    /// Waiting, with a choice (a result, a name, a copy to keep).
    Chosen,
    /// Waiting, without (none of them, no better name, not duplicates).
    Unchosen,
    /// Accepted, dismissed, or decided elsewhere meanwhile.
    Decided,
    /// Every one: waiting and decided.
    All,
}

impl Show {
    const ALL: [Show; 5] = [
        Show::All,
        Show::Waiting,
        Show::Chosen,
        Show::Unchosen,
        Show::Decided,
    ];
    fn label(self, step: Step) -> &'static str {
        match self {
            Show::Waiting => "Waiting for you",
            Show::Chosen => step.kinds().0,
            Show::Unchosen => step.kinds().1,
            Show::Decided => "Decided",
            Show::All => "All",
        }
    }
    /// Indented in the menu: a part of Waiting for you.
    fn is_part(self) -> bool {
        matches!(self, Show::Chosen | Show::Unchosen)
    }
    fn hover(self) -> &'static str {
        match self {
            Show::All => "Every suggestion in this step: waiting for you and decided",
            Show::Waiting => "Suggestions you haven't accepted or dismissed yet. The two lines under it split these in two: each one is in exactly one of them",
            Show::Chosen => "Waiting for you, where the model made a choice (a result, a name, a copy to keep)",
            Show::Unchosen => "Waiting for you, where the model said no (none of the results, no better name, not duplicates)",
            Show::Decided => "Accepted or dismissed by you, or settled meanwhile some other way (by hand in Lookup or the Dupe Checker)",
        }
    }
    fn keeps(self, s: &Suggestion) -> bool {
        match self {
            Show::Waiting => s.state == "new",
            Show::Chosen => s.state == "new" && s.choice.is_some(),
            Show::Unchosen => s.state == "new" && s.choice.is_none(),
            Show::Decided => s.state != "new",
            Show::All => true,
        }
    }
}

/// Suggestions to forget, so the model is asked about them again.
enum Again {
    /// These (by gallery; accepted ones stay).
    These(Vec<i64>),
    /// Every one in the step waiting for you.
    All,
}

/// What the list shows of a gallery's review besides the suggestion.
#[derive(Clone, Copy, Default)]
struct Facts {
    pages: i64,
    /// The picked result's pages, when known.
    proposed_pages: Option<i64>,
    /// Which result the model picked (0: the lookup's own top pick).
    rank: Option<usize>,
    /// The lookup's own score for its best match.
    score: f64,
}

/// A column's sort key.
#[derive(Clone, PartialEq, PartialOrd)]
enum Key {
    Num(f64),
    Text(String),
}

/// One line of the list.
struct Row {
    s: Suggestion,
    cells: Vec<(String, Color32)>,
    keys: Vec<Key>,
}

#[derive(Default)]
pub struct AiUi {
    /// Shown in place of the library (the top bar's AI check).
    pub open: bool,
    loaded: bool,
    url: String,
    model: String,
    pictures: bool,
    think: bool,
    /// How much goes with each question (picture sizes, how many results).
    tuning: llm::Tuning,
    /// An API key being typed (a saved one is never shown).
    key: String,
    key_saved: bool,
    /// The server's models, once asked (or why not).
    models: Arc<Mutex<Option<Result<Vec<String>, String>>>>,
    running: Arc<AtomicBool>,
    /// The step being run.
    running_step: Step,
    stop: Arc<AtomicBool>,
    /// (done, of) for the run going on.
    progress: Arc<Mutex<(usize, usize)>>,
    /// When the run going on started, and where its progress was then (for the rate and
    /// the time left).
    run_started: Option<(std::time::Instant, usize)>,
    /// The run queued searches of the model's: the lookup is to be started for them.
    want_lookup: Arc<AtomicBool>,
    /// Write searches when none of the results is it (Experimental).
    searches: bool,
    /// Why the last run stopped early.
    error: Arc<Mutex<Option<String>>>,
    pub step: Step,
    /// Each step's suggestions (by task), read now and then.
    lists: HashMap<&'static str, Vec<Suggestion>>,
    list_read: Option<Instant>,
    /// Accept everything at this confidence or more (0-1).
    threshold: f32,
    show: Show,
    /// The suggestion picked in the list (its details at the side), by gallery.
    selected: Option<i64>,
    /// Several picked (Ctrl or Shift click, Ctrl+A), and where a Shift click runs from.
    pub(crate) picked: std::collections::BTreeSet<i64>,
    anchor: Option<i64>,
    /// Each gallery's pages and the lookup's own score, and the picked result's pages,
    /// read from the Review list (for the columns), and when.
    facts: HashMap<i64, Facts>,
    facts_read: Option<Instant>,
    /// The not-found step: each gallery's sites and pages (for the columns).
    lost: HashMap<i64, llm::NotFound>,
    /// A not-found suggestion's name as being edited before accepting: (gallery, name).
    edit_name: Option<(i64, String)>,
    /// A duplicates suggestion's copies, read when picked.
    copies: Option<(i64, Vec<llm::Copy>)>,
    /// The Statistics page is shown instead of the suggestions; its period (index into
    /// PERIODS) and figures, read now and then.
    pub stats_open: bool,
    /// AI check is there at all (Settings → Tools): see `llm::enabled`.
    pub enabled: bool,
    /// Its settings are shown, on the left: to start with, until a model is chosen.
    pub show_settings: bool,
    stats_period: usize,
    stats: Option<(usize, Instant, llm::ReviewStats)>,
    /// Its review as the lookup has it (candidates, covers), read when picked.
    detail: Option<(i64, Option<pandeh_lookup::Review>)>,
    /// A link typed in place of the model's pick, for the gallery it was typed for.
    own_link: (i64, String),
    /// What each step has waiting to be asked about (galleries for review, not found,
    /// duplicate groups when the Dupe Checker has looked), and suggestions waiting for you
    /// (the top bar's count).
    to_ask: HashMap<&'static str, usize>,
    pub suggestions_waiting: usize,
    /// The top bar's count, by step, and when counted (every half minute, view open or not).
    waiting_by_step: Vec<(Step, usize)>,
    waiting_counted: Option<Instant>,
    /// The step's instructions as being edited: (step, text), read when the step is shown.
    instructions: Option<(Step, String)>,
    editions_apart: bool,
    /// Steps to run once the run going on is done (Ask again meanwhile), in order.
    queued: Vec<Step>,
}

impl App {
    /// Whether AI check is there: read when PandEH starts.
    pub(crate) fn ai_load_enabled(&mut self) {
        self.ai.enabled = self.args.ai || llm::enabled(&self.conn);
    }

    /// Turn AI check on or off. Off leaves nothing of it running or on screen; its
    /// suggestions, instructions and server stay as they are for when it is on again.
    pub(crate) fn set_ai_enabled(&mut self, on: bool) {
        self.ai.enabled = on;
        self.save_setting(llm::ENABLED_SETTING, (on as u8).to_string());
        self.ai.want_lookup.store(false, Ordering::Relaxed);
        if on {
            self.ai_changed();
        } else {
            self.ai.stop.store(true, Ordering::SeqCst);
            self.ai.queued.clear();
            self.ai.open = false;
            self.doubles.back_to_ai = false;
        }
    }

    fn ai_load(&mut self) {
        if self.ai.loaded {
            return;
        }
        let ep = Endpoint::from_settings(&self.conn);
        self.ai.url = ep.url;
        self.ai.model = ep.model;
        self.ai.pictures = ep.pictures;
        self.ai.think = ep.think;
        self.ai.tuning = llm::Tuning::load(&self.conn);
        self.ai.key_saved = ep.key.is_some();
        self.ai.threshold = 0.9;
        self.ai.editions_apart = llm::editions_apart(&self.conn);
        self.ai.searches = llm::searches_on(&self.conn);
        self.ai.show_settings = match pandeh_core::db::get_setting(&self.conn, "ai_sidebar") {
            Some(on) => on == "1",
            None => self.ai.model.trim().is_empty(),
        };
        self.ai.loaded = true;
    }

    fn ai_endpoint(&self) -> Endpoint {
        Endpoint {
            url: self.ai.url.clone(),
            model: self.ai.model.clone(),
            key: pandeh_lookup::net::session(llm::KEY_SITE).filter(|k| !k.trim().is_empty()),
            pictures: self.ai.pictures,
            think: self.ai.think,
        }
    }

    /// The duplicate groups the Dupe Checker has now, each sorted (None: it hasn't looked).
    fn ai_dupe_groups(&self) -> Option<Vec<Vec<i64>>> {
        self.tools.dupes.as_ref().map(|l| {
            l.iter()
                .map(|g| {
                    let mut ids = g.ids.clone();
                    ids.sort_unstable();
                    ids
                })
                .collect()
        })
    }

    /// Suggestions waiting for you in every step, for the top bar (and each step's, for its
    /// hover): counted every half minute, those decided elsewhere meanwhile left out.
    pub(crate) fn ai_waiting(&mut self) -> (usize, String) {
        if self
            .ai
            .waiting_counted
            .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
        {
            self.ai.waiting_counted = Some(Instant::now());
            let _ = llm::revive_reviews(&self.conn);
            let _ = llm::prune_reviews(&self.conn);
            let _ = llm::prune_not_found(&self.conn);
            self.ai.waiting_by_step = Step::ALL
                .iter()
                .map(|st| {
                    let n: i64 = self
                        .conn
                        .query_row(
                            "SELECT count(*) FROM ai_suggestions WHERE task=?1 AND state='new'",
                            [st.task()],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    (*st, n as usize)
                })
                .collect();
            self.ai.suggestions_waiting = self.ai.waiting_by_step.iter().map(|x| x.1).sum();
        }
        let each = self
            .ai
            .waiting_by_step
            .iter()
            .map(|(st, n)| format!("{} {n}", st.label()))
            .collect::<Vec<_>>()
            .join(" · ");
        (self.ai.suggestions_waiting, each)
    }

    /// The library changed (a scan, an edit): the counts and lists are read again when next
    /// shown, not up to half a minute later.
    pub(crate) fn ai_changed(&mut self) {
        self.ai.list_read = None;
        self.ai.facts_read = None;
        self.ai.waiting_counted = None;
    }

    fn ai_refresh(&mut self) {
        let _ = llm::revive_reviews(&self.conn);
        let _ = llm::prune_reviews(&self.conn);
        let _ = llm::prune_not_found(&self.conn);
        if let Some(groups) = self.ai_dupe_groups() {
            let _ = llm::prune_dupes(&self.conn, &groups);
            self.ai.to_ask.insert(llm::TASK_DUPES, groups.len());
        }
        for step in Step::ALL {
            self.ai.lists.insert(
                step.task(),
                llm::suggestions(&self.conn, step.task()).unwrap_or_default(),
            );
        }
        self.ai.suggestions_waiting = self
            .ai
            .lists
            .values()
            .flatten()
            .filter(|s| s.state == "new")
            .count();
        if let Ok(n) = self.conn.query_row(
            "SELECT count(*) FROM lookup_queue WHERE state='review'",
            [],
            |r| r.get::<_, i64>(0),
        ) {
            self.ai.to_ask.insert(TASK_REVIEW, n as usize);
        }
        self.ai.list_read = Some(Instant::now());
        // The columns' facts: every review read once (slower), so not every refresh.
        if self
            .ai
            .facts_read
            .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
        {
            let by_url: HashMap<i64, String> = self
                .ai
                .lists
                .get(TASK_REVIEW)
                .into_iter()
                .flatten()
                .filter_map(|s| s.choice.as_ref().map(|(u, _)| (s.gallery_id, u.clone())))
                .collect();
            self.ai.facts = pandeh_lookup::reviews_all(&self.conn, None)
                .unwrap_or_default()
                .into_iter()
                .map(|r| {
                    let rank = by_url
                        .get(&r.gallery_id)
                        .and_then(|u| r.candidates.iter().position(|c| &c.url == u));
                    let proposed_pages = rank.and_then(|i| {
                        r.candidates[i]
                            .listing
                            .as_ref()
                            .map(|l| l.pages)
                            .or(r.metadata.as_ref().filter(|_| i == 0).map(|m| m.pages))
                            .filter(|p| *p > 0)
                    });
                    (
                        r.gallery_id,
                        Facts {
                            pages: r.local_pages,
                            proposed_pages,
                            rank,
                            score: r.confidence,
                        },
                    )
                })
                .collect();
            let lost = llm::not_found(&self.conn).unwrap_or_default();
            self.ai.to_ask.insert(llm::TASK_NOT_FOUND, lost.len());
            // Those decided meanwhile keep what was known of them.
            for n in lost {
                self.ai.lost.insert(n.gallery_id, n);
            }
            self.ai.facts_read = Some(Instant::now());
        }
    }

    /// Start the lookup for searches the model wrote (its run is on another thread).
    pub(crate) fn ai_lookup_wanted(&mut self, ctx: &egui::Context) {
        if self.ai.want_lookup.load(Ordering::Relaxed)
            && !self.lookup.running.load(Ordering::Relaxed)
        {
            self.ai.want_lookup.store(false, Ordering::Relaxed);
            if self.lookup.enabled {
                self.start_lookup(ctx);
            }
        }
    }

    /// Ask the model about everything a step has waiting that it hasn't answered for yet.
    fn ai_run(&mut self, ctx: &egui::Context, step: Step) {
        if self.ai.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.ai.running_step = step;
        self.ai.stop.store(false, Ordering::SeqCst);
        *self.ai.progress.lock().unwrap_or_else(|e| e.into_inner()) = (0, 0);
        self.ai.run_started = Some((std::time::Instant::now(), 0));
        llm::reset_speed();
        *self.ai.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let (ep, db_path, ctx) = (self.ai_endpoint(), self.db_path.clone(), ctx.clone());
        let (running, stop, progress, error) = (
            self.ai.running.clone(),
            self.ai.stop.clone(),
            self.ai.progress.clone(),
            self.ai.error.clone(),
        );
        let roots: HashMap<i64, std::path::PathBuf> = self
            .roots
            .iter()
            .map(|(id, r)| (*id, std::path::PathBuf::from(&r.path)))
            .collect();
        // The Dupe Checker's groups as it has them (with their reasons); found afresh otherwise.
        let groups: Option<Vec<pandeh_core::dupes::Group>> = self.tools.dupes.clone();
        // The model's own searches are the lookup's to make: only while that is on.
        let searches = (self.lookup.enabled && llm::searches_on(&self.conn)).then(|| Searches {
            want: self.ai.want_lookup.clone(),
            lookup: self.lookup.running.clone(),
        });
        std::thread::spawn(move || {
            let result = match step {
                Step::Review => {
                    review_pass(&db_path, &ep, &roots, searches, &stop, &progress, &ctx)
                }
                Step::NotFound => not_found_pass(&db_path, &ep, &roots, &stop, &progress, &ctx),
                Step::Dupes => dupes_pass(&db_path, &ep, &roots, groups, &stop, &progress, &ctx),
            };
            if let Err(e) = result {
                pandeh_core::log::warn("ai", format!("AI check stopped: {e:#}"));
                *error.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{e:#}"));
            }
            running.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }
}

/// Suggestions accepted or dismissed, and what came of it.
#[derive(Default)]
struct Acted {
    ok: usize,
    /// Left alone, and why the first of them was.
    failed: usize,
    why: Option<String>,
    /// Galleries went back to the lookup's queue.
    start: bool,
    /// Groups of duplicates decided on.
    kept: pandeh_core::dupes::Kept,
}

/// Accept these suggestions, or dismiss them, in steps (db::in_steps); each its own entry in
/// Tools → Undo. `groups`: the Dupe Checker's (each sorted), when it has been run. `online`:
/// the lookup is on, to read what an accepted match's tags are.
fn act_on(
    conn: &Connection,
    task: &str,
    these: &[Suggestion],
    accept: bool,
    groups: Option<&std::collections::HashSet<Vec<i64>>>,
    online: bool,
) -> Acted {
    let mut out = Acted::default();
    let steps = pandeh_core::db::in_steps(conn, these, |c, s| {
        if !accept {
            return llm::set_state(c, s.gallery_id, task, "dismissed");
        }
        // Out of date is not an error: it is marked as such, which has to be kept.
        let stale = match task {
            llm::TASK_NOT_FOUND => accept_name(c, s, &mut out)?,
            llm::TASK_DUPES => accept_dupes(c, s, groups, &mut out)?,
            _ => accept_review(c, s, online, &mut out)?,
        };
        if let Some(why) = stale {
            out.failed += 1;
            out.why.get_or_insert(why.to_string());
        }
        Ok(())
    });
    match steps {
        Ok(steps) => {
            out.ok = steps.done - out.failed;
            out.failed += steps.failed;
            out.why = out.why.or(steps.why);
        }
        Err(e) => {
            // Saved up to here; the rest are still waiting.
            out.failed = these.len();
            out.why = Some(format!("{e:#}"));
        }
    }
    out
}

fn accept_review(
    conn: &Connection,
    s: &Suggestion,
    online: bool,
    out: &mut Acted,
) -> anyhow::Result<Option<&'static str>> {
    let gid = s.gallery_id;
    let now = pandeh_core::now_ms();
    let reviews = pandeh_lookup::reviews_all(conn, Some(gid))?;
    let Some(r) = reviews.into_iter().find(|r| r.site == s.site) else {
        llm::set_state(conn, gid, TASK_REVIEW, llm::GONE)?;
        return Ok(Some("no longer waiting for review"));
    };
    let what = pandeh_core::history::what(conn, &[gid]);
    match &s.choice {
        Some((url, _)) => {
            let Some(i) = r.candidates.iter().position(|c| &c.url == url) else {
                llm::set_state(conn, gid, TASK_REVIEW, llm::GONE)?;
                return Ok(Some("its search results changed since"));
            };
            let summary = format!("Match accepted: {what}");
            pandeh_core::history::change(conn, "lookup", &summary, &[gid], |c| {
                pandeh_lookup::accept(c, &r, i, now)
            })?;
            // A choice whose tags are not known yet is fetched by the queue.
            out.start |= online;
        }
        None => {
            let summary = format!("Review skipped: {what}");
            pandeh_core::history::change(conn, "lookup", &summary, &[gid], |c| {
                pandeh_lookup::skip(c, gid, &r.site, now)
            })?;
        }
    }
    // The model's call, not yours: kept out of how often the lookup (or the model) was right.
    pandeh_core::lookup_stats::mark_ai(conn, gid, &s.site)?;
    llm::set_state(conn, gid, TASK_REVIEW, "accepted")?;
    Ok(None)
}

/// A new name: kept as the name to search by, and searched again. No better name: noted as
/// seen, nothing else.
fn accept_name(
    conn: &Connection,
    s: &Suggestion,
    out: &mut Acted,
) -> anyhow::Result<Option<&'static str>> {
    let gid = s.gallery_id;
    let Some((_, name)) = &s.choice else {
        llm::set_state(conn, gid, llm::TASK_NOT_FOUND, "accepted")?;
        return Ok(None);
    };
    let summary = format!(
        "Searched again as {name}: {}",
        pandeh_core::history::what(conn, &[gid])
    );
    let queued = pandeh_core::history::change(conn, "lookup", &summary, &[gid], |c| {
        llm::accept_search(c, gid, name, pandeh_core::now_ms())
    })?;
    out.start |= queued > 0;
    Ok((queued == 0).then_some("it's no longer waiting as not found"))
}

/// Keep the copy picked (the others' tags, collections and links move to it, and they go
/// to the delete queue), or mark the group not duplicates: as the Dupe Checker does.
fn accept_dupes(
    conn: &Connection,
    s: &Suggestion,
    groups: Option<&std::collections::HashSet<Vec<i64>>>,
    out: &mut Acted,
) -> anyhow::Result<Option<&'static str>> {
    let (ids, keep) = llm::dupes_group(s);
    let gone = |why| -> anyhow::Result<Option<&'static str>> {
        llm::set_state(conn, s.gallery_id, llm::TASK_DUPES, llm::GONE)?;
        Ok(Some(why))
    };
    if groups.is_some_and(|g| !g.contains(&ids)) {
        return gone("that group isn't in the Dupe Checker any more");
    }
    for g in &ids {
        let here = conn
            .prepare_cached("SELECT 1 FROM galleries WHERE id=?1")?
            .exists([g])?;
        if !here {
            return gone("one of its copies is no longer in the library");
        }
    }
    // First, as deciding on the group can take its suggestion with it.
    llm::set_state(conn, s.gallery_id, llm::TASK_DUPES, "accepted")?;
    match keep {
        Some(_) => out.kept.keep(conn, &ids, keep)?,
        None => {
            pandeh_core::dupes::not_duplicates(conn, &ids)?;
            out.kept.settled.push((ids, None));
        }
    }
    Ok(None)
}

/// The model's own searches during a review run: a flag to have the lookup started, and
/// whether it is running.
struct Searches {
    want: Arc<AtomicBool>,
    lookup: Arc<AtomicBool>,
}

/// The run itself, on its own thread with its own connection. With `searches`, galleries
/// that come back to review from the model's searches are asked about again as they do.
fn review_pass(
    db_path: &std::path::Path,
    ep: &Endpoint,
    roots: &std::collections::HashMap<i64, std::path::PathBuf>,
    searches: Option<Searches>,
    stop: &AtomicBool,
    progress: &Mutex<(usize, usize)>,
    ctx: &egui::Context,
) -> anyhow::Result<()> {
    let conn = pandeh_core::db::open(db_path)?;
    let tuning = llm::Tuning::load(&conn);
    let _ = llm::prune_reviews(&conn);
    // Those the model gave no answer for: not again in this run.
    let mut unanswered: std::collections::HashSet<i64> = Default::default();
    let to_ask =
        |unanswered: &std::collections::HashSet<i64>| -> anyhow::Result<Vec<pandeh_lookup::Review>> {
            Ok(pandeh_lookup::reviews_all(&conn, None)?
                .into_iter()
                .filter(|r| {
                    !unanswered.contains(&r.gallery_id)
                        && !llm::suggested(&conn, r.gallery_id, TASK_REVIEW, &ep.model)
                            .unwrap_or(false)
                })
                .collect())
        };
    let mut todo = to_ask(&unanswered)?;
    let activity = pandeh_core::log::begin(
        "ai",
        format!(
            "AI check: {} galleries waiting for review, with {}",
            todo.len(),
            ep.model
        ),
    );
    let (system, apart) = (
        llm::system_for(&conn, TASK_REVIEW),
        llm::editions_apart(&conn),
    );
    let http = pandeh_lookup::net::Http::default();
    let searching = searches.as_ref().map(|_| llm::system_searches());
    let mut failures = 0;
    let mut done = 0;
    let mut searched = 0;
    // Questions gone through before the ones in `todo`.
    let mut before = 0;
    'run: loop {
        for (i, r) in todo.iter().enumerate() {
            if stop.load(Ordering::SeqCst) {
                break 'run;
            }
            *progress.lock().unwrap_or_else(|e| e.into_inner()) = (before + i, before + todo.len());
            activity.set(format!(
                "AI check: {} of {} waiting for review",
                before + i + 1,
                before + todo.len()
            ));
            ctx.request_repaint();
            // The gallery's first file names, and its cover.
            let (root_id, rel, kind, cover): (i64, String, i64, i64) = conn.query_row(
                "SELECT root_id, path, kind, cover_page FROM galleries WHERE id=?1",
                [r.gallery_id],
                |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?)),
            )?;
            let names: Vec<String> = {
                let mut st = conn.prepare(
                    "SELECT filename FROM pages WHERE gallery_id=?1 ORDER BY idx LIMIT 5",
                )?;
                let rows = st.query_map([r.gallery_id], |x| x.get(0))?;
                rows.collect::<pandeh_core::rusqlite::Result<_>>()?
            };
            let mut pictures = Vec::new();
            let mut covers = vec![false; r.candidates.len().min(tuning.results)];
            if ep.pictures {
                let cover_name: Option<String> = conn
                    .query_row(
                        "SELECT filename FROM pages WHERE gallery_id=?1 AND idx=?2",
                        [r.gallery_id, cover],
                        |x| x.get(0),
                    )
                    .ok();
                let own = roots
                    .get(&root_id)
                    .zip(cover_name)
                    .and_then(|(root, name)| {
                        pandeh_core::io::read_page(&pandeh_core::io::PageSource::new(
                            root, &rel, kind, &name,
                        ))
                        .ok()
                    })
                    .and_then(|b| llm::picture(&b, tuning.cover_px));
                // The results' covers only beside the gallery's own (the first picture is always it).
                if let Some(own) = own {
                    pictures.push(own);
                    for (n, shown) in covers.iter_mut().enumerate().take(tuning.result_covers) {
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        if let Some(p) = llm::cover_url(r, n)
                            .and_then(|u| http.get_bytes(&u).ok())
                            .and_then(|b| llm::picture(&b, tuning.cover_px))
                        {
                            pictures.push(p);
                            *shown = true;
                        }
                    }
                }
            }
            let question = llm::review_question_of(r, &names, &covers, tuning.results);
            match llm::ask_until(ep, &system, &question, &pictures, stop) {
                Ok(answer) => {
                    failures = 0;
                    done += 1;
                    let s = llm::review_answer_of(
                        r,
                        &answer,
                        &ep.model,
                        pandeh_core::now_ms(),
                        apart,
                        tuning.results,
                    );
                    let none = s.choice.is_none();
                    llm::save(&conn, TASK_REVIEW, &s)?;
                    // None of them, and nothing nearly its title: the model's own searches, once.
                    let (Some(system), Some(link)) = (&searching, &searches) else {
                        continue;
                    };
                    if none && llm::worth_searching(r) && !llm::searched(&conn, r.gallery_id)? {
                        let own = &pictures[..pictures.len().min(1)];
                        match llm::ask_until(
                            ep,
                            system,
                            &llm::searches_question(r, &names, !own.is_empty()),
                            own,
                            stop,
                        ) {
                            Ok(answer) => {
                                if llm::search_further(
                                    &conn,
                                    r,
                                    &llm::searches_answer(&answer),
                                    &ep.model,
                                    pandeh_core::now_ms(),
                                )? {
                                    searched += 1;
                                    link.want.store(true, Ordering::Relaxed);
                                }
                            }
                            Err(_) if stop.load(Ordering::SeqCst) => break 'run,
                            Err(e) => pandeh_core::log::warn(
                                "ai",
                                format!("AI check: no searches for {}: {e:#}", r.local_title),
                            ),
                        }
                    }
                }
                Err(_) if stop.load(Ordering::SeqCst) => break 'run,
                Err(e) => {
                    failures += 1;
                    unanswered.insert(r.gallery_id);
                    pandeh_core::log::warn(
                        "ai",
                        format!("AI check: no suggestion for {}: {e:#}", r.local_title),
                    );
                    // The server down, or the model refusing every time: stop rather than go through them all.
                    if failures >= 3 {
                        anyhow::bail!("three questions in a row went unanswered, the last: {e:#}");
                    }
                }
            }
        }
        before += todo.len();
        todo.clear();
        // Those out to be searched by the model's words come back to review as the lookup gets
        // through them. It has half a minute to start (or start again); stopped, the rest are
        // asked about in the next run.
        let Some(link) = &searches else { break };
        // Looked at once in any case: some may be back already.
        let mut left = usize::MAX;
        if pandeh_lookup::ai_searches_waiting(&conn)? > 0 {
            link.want.store(true, Ordering::Relaxed);
        }
        let mut idle = Instant::now();
        loop {
            if stop.load(Ordering::SeqCst) {
                break 'run;
            }
            let now_left = pandeh_lookup::ai_searches_waiting(&conn)?;
            if now_left < left || now_left == 0 {
                left = now_left;
                todo = to_ask(&unanswered)?;
                if !todo.is_empty() {
                    break;
                }
                if left == 0 {
                    break 'run;
                }
            }
            if link.lookup.load(Ordering::Relaxed) {
                idle = Instant::now();
            } else if idle.elapsed() > Duration::from_secs(30) {
                pandeh_core::log::info("ai", format!("AI check: the lookup isn't running; {left} galleries wait for the model's searches"));
                break 'run;
            }
            *progress.lock().unwrap_or_else(|e| e.into_inner()) = (before, before + left);
            activity.set(format!(
                "AI check: {left} galleries being searched for by the model's words"
            ));
            ctx.request_repaint();
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    if !stop.load(Ordering::SeqCst) {
        let mut p = progress.lock().unwrap_or_else(|e| e.into_inner());
        p.0 = p.1;
    }
    pandeh_core::log::info("ai", format!("AI check: {done} suggestions for galleries waiting for review; {searched} searched further by the model's words"));
    Ok(())
}

/// What the model is told for the step shown: the built-in instructions, or the user's own.
fn instructions_settings(app: &mut App, ui: &mut egui::Ui, step: Step) {
    let task = step.task();
    if app
        .ai
        .instructions
        .as_ref()
        .is_none_or(|(st, _)| *st != step)
    {
        app.ai.instructions = Some((step, llm::instructions(&app.conn, task)));
    }
    let Some((_, text)) = app.ai.instructions.as_mut() else {
        return;
    };
    ui.weak(format!(
        "What the model goes by for {}. Write what you want looked for or preferred: the facts of each gallery are added on their own, and so is how to answer (the JSON the answer is read from), so leave that out.",
        step.label()
    ));
    ui.add(
        egui::TextEdit::multiline(text)
            .desired_width(f32::INFINITY)
            .desired_rows(10)
            .font(egui::TextStyle::Small),
    );
    let text = text.clone();
    let saved = llm::instructions(&app.conn, task);
    let mut save: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(text.trim() != saved.trim(), egui::Button::new("Save"))
            .on_hover_text("Used from the next run on. Suggestions still waiting are asked again with these; ones you accepted or dismissed stay")
            .clicked()
        {
            save = Some(text.clone());
        }
        if ui.add_enabled(text.trim() != saved.trim(), egui::Button::new("Undo changes")).clicked() {
            app.ai.instructions = Some((step, saved.clone()));
        }
        if ui
            .add_enabled(llm::instructions_edited(&app.conn, task) || text.trim() != llm::default_instructions(task).trim(), egui::Button::new("Built-in instructions"))
            .on_hover_text("Back to PandEH's own instructions for this step")
            .clicked()
        {
            save = Some(String::new());
        }
    });
    if let Some(new) = save {
        match llm::set_instructions(&app.conn, task, &new, pandeh_core::now_ms()) {
            Ok(changed) => {
                app.ai.instructions = Some((step, llm::instructions(&app.conn, task)));
                if changed {
                    app.ai.list_read = None;
                    app.ai.waiting_counted = None;
                    app.status = Some(format!(
                        "{}: instructions saved; run the step to ask again what's waiting.",
                        step.label()
                    ));
                }
            }
            Err(e) => app.status = Some(format!("Could not save the instructions: {e:#}")),
        }
    }
    if step == Step::Review {
        ui.add_space(4.0);
        if ui
            .checkbox(&mut app.ai.searches, "Write searches when none fits (Experimental)")
            .on_hover_text("When the model says none of the results is the gallery, and none has nearly its title, it writes up to three searches of its own (from the cover, the names and other spellings). The lookup makes them, one at a time at its usual pace, and the gallery comes back to review with what they find, for the model to judge. Once for each gallery, on E-Hentai and ExHentai, with the lookup turned on. From the next run on")
            .changed()
        {
            app.save_setting(llm::SEARCHES_SETTING, (app.ai.searches as u8).to_string());
        }
    }
    if step != Step::NotFound {
        ui.add_space(4.0);
        if ui
            .checkbox(&mut app.ai.editions_apart, "Editions are separate releases")
            .on_hover_text(format!(
                "A pick of another edition than the gallery's (decensored, uncensored, colorized, by their names) is never more than {:.0}% sure, so it waits for you. Off for instructions that prefer one edition whatever the copy's: the reason still says the editions differ",
                llm::EDITION_CAP * 100.0
            ))
            .changed()
        {
            app.save_setting(llm::EDITIONS_APART_SETTING, (app.ai.editions_apart as u8).to_string());
        }
        if step == Step::Dupes {
            ui.weak("The Dupe Checker never groups look-alike copies of different editions, so only copies with the same files reach this step whatever the instructions say.");
        }
    }
}

/// The settings beside the suggestions, and the button that shows them.
const SETTINGS: &str = "AI check settings";

/// AI check on or off, on Settings → Tools.
pub(crate) fn enabled_setting(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.ai.enabled;
    if ui
        .checkbox(&mut on, "Enable AI check (Experimental)")
        .on_hover_text("Adds AI check to the top bar: a language model, on your own computer or a server you choose, suggests what to do with galleries waiting for review, galleries not found and duplicates. Nothing changes until you accept a suggestion. Turning it off stops it; its suggestions and settings are kept")
        .changed()
    {
        app.set_ai_enabled(on);
    }
}

/// The model server's settings.
fn server_settings(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    ui.weak("Any server with the OpenAI chat API: Ollama (the address below), llama.cpp's server, LM Studio, vLLM, or a hosted one with an API key. A model that reads pictures (Qwen2.5-VL, Qwen3-VL, Gemma 3) is shown covers as well.");
    // The boxes no wider than the sidebar leaves room for beside their names.
    let room = (ui.available_width() - 64.0).max(100.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("Address");
        let r = ui.add(
            egui::TextEdit::singleline(&mut app.ai.url)
                .desired_width(room.min(220.0))
                .hint_text(llm::DEFAULT_URL),
        );
        if r.lost_focus() {
            app.save_setting(llm::URL_SETTING, app.ai.url.trim().to_string());
        }
        if ui
            .button("Find models")
            .on_hover_text("Asks the server which models it has")
            .clicked()
        {
            app.save_setting(llm::URL_SETTING, app.ai.url.trim().to_string());
            let (ep, slot, ctx) = (app.ai_endpoint(), app.ai.models.clone(), ctx.clone());
            std::thread::spawn(move || {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(llm::models(&ep).map_err(|e| format!("{e:#}")));
                ctx.request_repaint();
            });
        }
    });
    let models = app
        .ai
        .models
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    ui.horizontal(|ui| {
        ui.label("Model");
        let before = app.ai.model.clone();
        match &models {
            Some(Ok(list)) if !list.is_empty() => {
                egui::ComboBox::from_id_salt("ai-model")
                    .selected_text(if app.ai.model.is_empty() {
                        "Choose…"
                    } else {
                        app.ai.model.as_str()
                    })
                    .width(room.min(260.0))
                    .truncate()
                    .show_ui(ui, |ui| {
                        for m in list {
                            ui.selectable_value(&mut app.ai.model, m.clone(), m);
                        }
                    });
            }
            _ => {
                ui.add(
                    egui::TextEdit::singleline(&mut app.ai.model)
                        .desired_width(room.min(260.0))
                        .hint_text("qwen2.5vl:7b"),
                );
            }
        }
        if app.ai.model != before {
            app.save_setting(llm::MODEL_SETTING, app.ai.model.trim().to_string());
        }
    });
    match &models {
        Some(Err(e)) => {
            ui.colored_label(crate::lookup_ui::WARN, e);
        }
        Some(Ok(list)) if list.is_empty() => {
            ui.weak("The server has no models yet (Ollama: ollama pull qwen2.5vl:7b).");
        }
        _ => {}
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("API key");
        ui.add(
            egui::TextEdit::singleline(&mut app.ai.key)
                .password(true)
                .desired_width(room.min(160.0))
                .hint_text(if app.ai.key_saved {
                    "saved"
                } else {
                    "none needed locally"
                }),
        );
        if ui
            .add_enabled(!app.ai.key.trim().is_empty(), egui::Button::new("Save"))
            .on_hover_text("Kept in the system's credential store, as the sites' sign-ins are")
            .clicked()
        {
            match pandeh_lookup::net::set_session(llm::KEY_SITE, app.ai.key.trim()) {
                Ok(()) => app.ai.key_saved = true,
                Err(e) => app.status = Some(format!("Could not save the key: {e:#}")),
            }
            app.ai.key.clear();
        }
        if app.ai.key_saved && ui.button("Forget").clicked() {
            let _ = pandeh_lookup::net::set_session(llm::KEY_SITE, "");
            app.ai.key_saved = false;
        }
    });
    if ui
        .checkbox(&mut app.ai.pictures, "Send covers")
        .on_hover_text("The gallery's cover and the search results' covers go to the model with the text. On for a model that reads pictures; off for one that doesn't (its questions fail otherwise)")
        .changed()
    {
        app.save_setting(llm::PICTURES_SETTING, (app.ai.pictures as u8).to_string());
    }
    if ui
        .checkbox(&mut app.ai.think, "Let the model think first")
        .on_hover_text("For a model that reasons before answering (Qwen3 and others). Much slower: in a trial a question took a minute and a half instead of seven seconds, and it judged worse. Off asks it to answer straight away")
        .changed()
    {
        app.save_setting(llm::THINK_SETTING, (app.ai.think as u8).to_string());
    }
    tuning_settings(app, ui);
    if !app.ai_endpoint().local() {
        ui.colored_label(crate::lookup_ui::WARN, "This address isn't on this computer: titles, file names and (with Send covers) covers go to it.");
    }
}

/// The run's pace on the progress line: how fast the model writes and reads, the time per
/// gallery (pictures fetched and all), and the time left at that pace.
fn run_metrics(
    ui: &mut egui::Ui,
    started: Option<(std::time::Instant, usize)>,
    done: usize,
    of: usize,
) {
    let sp = llm::speed();
    let mut parts = Vec::new();
    if let Some(w) = sp.writing() {
        parts.push(format!("{w:.1} tokens/s"));
    }
    if let Some(r) = sp.reading() {
        parts.push(format!("reads {r:.0} tokens/s"));
    } else if let Some(w) = sp.wait() {
        parts.push(format!("{w:.1} s before answering"));
    }
    if let Some((at, from)) = started {
        let finished = done.saturating_sub(from);
        let secs = at.elapsed().as_secs_f64();
        if finished > 0 && secs > 0.5 {
            let each = secs / finished as f64;
            parts.push(format!(
                "{each:.1} s each ({:.2}/s, {:.1}/min)",
                1.0 / each,
                60.0 / each
            ));
            // The one being asked has had part of its time already.
            let into = (secs - finished as f64 * each).clamp(0.0, each);
            let left = (of.saturating_sub(done) as f64 * each - into).max(0.0);
            parts.push(format!("about {} left", duration_text(left)));
        }
    }
    if sp.unasked_thinking > 0 {
        ui.colored_label(crate::lookup_ui::WARN, format!("⚠ The model thinks before answering although asked not to ({} of {} answers): much slower", sp.unasked_thinking, sp.answers.max(sp.unasked_thinking)))
            .on_hover_text("This model always thinks first (Qwen3-VL's default tag in Ollama is its thinking version): every question takes many times longer, and some never finish (they're cut off and fail). Its instruct version answers straight away: pick that in Model server. Or turn on Let the model think first to give it room to finish");
    }
    if parts.is_empty() {
        return;
    }
    ui.weak(parts.join("  ·  ")).on_hover_text(
        "Since this run started:\n\
         • tokens/s: how fast the model writes its answers (thinking included, when it thinks)\n\
         • reads tokens/s: how fast it takes in each question, pictures included (when the server counts them; otherwise the wait before each answer starts)\n\
         • s each: the whole time per gallery, covers fetched and all\n\
         • left: at that pace, for the rest of this step",
    );
}

/// "45 s", "12 min", "1 h 05 min".
fn duration_text(secs: f64) -> String {
    let s = secs.round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", (s + 30) / 60)
    } else {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    }
}

/// How much goes with each question: picture sizes and how many search results.
fn tuning_settings(app: &mut App, ui: &mut egui::Ui) {
    let before = app.ai.tuning;
    let t = &mut app.ai.tuning;
    ui.add_space(4.0);
    ui.label(egui::RichText::new("What each question sends").strong())
        .on_hover_text("Fewer and smaller pictures make every question quicker; more and larger ones give the model more to go by. Compare models and settings in Statistics → by model");
    ui.add_enabled_ui(app.ai.pictures, |ui| {
        egui::Grid::new("ai-tuning").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
            ui.label("Cover size").on_hover_text("The covers' longer side: the gallery's, the search results' and the duplicate copies'. A model that reads pictures in detail (Qwen3-VL) spends far more time on a larger one");
            ui.add(egui::Slider::new(&mut t.cover_px, llm::Tuning::COVER_PX).step_by(32.0).suffix(" px"));
            ui.end_row();
            ui.label("Results' covers").on_hover_text("Lookup review: how many of the search results (the first ones) go with their covers. 0 sends only your gallery's");
            let most = t.results;
            ui.add(egui::Slider::new(&mut t.result_covers, 0..=most));
            ui.end_row();
            ui.checkbox(&mut t.inside, "Page from inside")
                .on_hover_text("Duplicate galleries: a page from a third of the way into each look-alike copy, where the speech shows its language (a translation shares the original's cover). Off sends the covers alone");
            ui.add_enabled(t.inside, egui::Slider::new(&mut t.page_px, llm::Tuning::PAGE_PX).step_by(64.0).suffix(" px"))
                .on_hover_text("That page's longer side: large enough for the speech to be read");
            ui.end_row();
        });
    });
    ui.horizontal(|ui| {
        ui.label("Search results").on_hover_text("Lookup review: how many search results (the first ones, as the lookup ranked them) the model chooses from. Fewer is quicker, but the right one may be further down");
        ui.add(egui::Slider::new(&mut t.results, llm::Tuning::RESULTS));
    });
    t.result_covers = t.result_covers.min(t.results);
    if ui.add_enabled(*t != llm::Tuning::default(), egui::Button::new("As they were")).on_hover_text("PandEH's own: covers 448 px, a page from inside at 768 px, 6 search results, 3 with covers").clicked() {
        *t = llm::Tuning::default();
    }
    if app.ai.tuning != before {
        app.save_setting(llm::Tuning::SETTING, app.ai.tuning.to_setting());
    }
}

/// The picked suggestion: both covers, both titles, the model's reason, and what to do.
/// What came of a choice key on a suggestion.
enum Own {
    /// It is what the model suggests: accept that.
    AsSuggested,
    /// Decided otherwise, and the suggestion dismissed.
    Decided,
    Nothing,
}

/// A choice key on a review suggestion: link that search result, or none of them.
fn own_result(app: &mut App, ctx: &egui::Context, s: &Suggestion, choice: Choice) -> Own {
    let review = pandeh_lookup::reviews_all(&app.conn, Some(s.gallery_id))
        .ok()
        .and_then(|l| l.into_iter().find(|r| r.site == s.site));
    let Some(r) = review else {
        return Own::Nothing;
    };
    let theirs = s.choice.as_ref().map(|(url, _)| url);
    let decision = match choice {
        Choice::Nth(n) => match r.candidates.get(n - 1) {
            Some(c) if Some(&c.url) == theirs => return Own::AsSuggested,
            Some(_) => Decision::Accept(n - 1),
            None => return Own::Nothing,
        },
        Choice::None if theirs.is_none() => return Own::AsSuggested,
        Choice::None => Decision::Skip,
        Choice::Together => return Own::Nothing,
    };
    app.decide(ctx, &r, decision);
    let _ = llm::set_state(&app.conn, s.gallery_id, TASK_REVIEW, "dismissed");
    Own::Decided
}

/// The one picked was decided on: the next in the list, or the one before the last.
fn next_after(app: &mut App, ids: &[i64], at: Option<usize>) {
    let next = at.and_then(|i| ids.get(i + 1).or(i.checked_sub(1).map(|p| &ids[p])));
    app.ai.selected = next.copied();
    app.ai.anchor = app.ai.selected;
    app.ai.detail = None;
    app.ai.copies = None;
    app.ai_refresh();
}

/// Hide the copy with this number of a duplicate group still in the Dupe Checker, which then
/// has it no more: whether it was hidden.
fn hide_copy(app: &mut App, ctx: &egui::Context, s: &Suggestion, n: usize) -> bool {
    let (ids, _) = llm::dupes_group(s);
    let still = app.ai_dupe_groups().is_none_or(|g| g.contains(&ids));
    let copies = llm::copies(&app.conn, &ids).unwrap_or_default();
    let Some(copy) = copies.get(n - 1).filter(|_| still) else {
        return false;
    };
    if app.tools.hidden_ids.contains(&copy.gallery_id) {
        return false;
    }
    app.hide_ids(ctx, vec![copy.gallery_id], true);
    app.drop_queued_from_dupes();
    true
}

/// A choice key on a duplicate group's suggestion: keep that copy, or they aren't duplicates.
fn own_copy(app: &mut App, ctx: &egui::Context, s: &Suggestion, choice: Choice) -> Own {
    let (ids, keep) = llm::dupes_group(s);
    let still = app.ai_dupe_groups().is_none_or(|g| g.contains(&ids));
    if !still {
        return Own::Nothing;
    }
    let pick = match choice {
        Choice::Nth(n) => match llm::copies(&app.conn, &ids).unwrap_or_default().get(n - 1) {
            Some(c) => Some(c.gallery_id),
            None => return Own::Nothing,
        },
        Choice::None => None,
        Choice::Together => {
            let _ = llm::set_state(&app.conn, s.gallery_id, llm::TASK_DUPES, "dismissed");
            app.group_galleries(ctx, vec![ids], None);
            return Own::Decided;
        }
    };
    if pick == keep {
        return Own::AsSuggested;
    }
    let of_group = |g: &&pandeh_core::dupes::Group| g.ids.iter().all(|id| ids.contains(id));
    let group = app
        .tools
        .dupes
        .as_ref()
        .and_then(|l| l.iter().find(of_group));
    if pick.is_none() && group.is_some_and(|g| g.exact) {
        app.status = Some(crate::dupes_ui::SAME_FILES.into());
        return Own::Nothing;
    }
    // First, as deciding on the group can take its suggestion with it.
    let _ = llm::set_state(&app.conn, s.gallery_id, llm::TASK_DUPES, "dismissed");
    match pick {
        Some(gid) => app.keep_duplicate(ctx, &ids, gid),
        None => app.not_duplicates(ctx, vec![ids]),
    }
    Own::Decided
}

fn review_details(
    app: &mut App,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    s: &Suggestion,
    act: &mut Option<(Suggestion, bool)>,
) {
    if app
        .ai
        .detail
        .as_ref()
        .is_none_or(|(g, _)| *g != s.gallery_id)
    {
        let r = pandeh_lookup::reviews_all(&app.conn, Some(s.gallery_id))
            .ok()
            .and_then(|l| l.into_iter().find(|r| r.site == s.site));
        app.ai.detail = Some((s.gallery_id, r));
    }
    let review = app.ai.detail.as_ref().and_then(|d| d.1.clone());
    let title = app
        .card(s.gallery_id)
        .map(|c| app.shown_title(&c.g))
        .unwrap_or_else(|| format!("Gallery {}", s.gallery_id));
    if ui
        .add(
            egui::Label::new(egui::RichText::new(&title).strong())
                .wrap()
                .sense(egui::Sense::click()),
        )
        .on_hover_text("Click to show it in the library")
        .clicked()
    {
        app.show_in_library(s.gallery_id);
    }
    let pick = review.as_ref().and_then(|r| {
        s.choice
            .as_ref()
            .and_then(|(u, _)| r.candidates.iter().position(|c| &c.url == u))
    });
    match (&s.choice, &review) {
        (Some((url, t)), _) => {
            ui.horizontal_wrapped(|ui| {
                ui.label("The model picked");
                ui.add(egui::Hyperlink::from_label_and_url(t, url).open_in_new_tab(true));
            });
        }
        (None, _) => {
            ui.label("The model says none of the results is this gallery.");
        }
    }
    ui.label(
        egui::RichText::new(format!("{:.0}% sure · {}", s.confidence * 100.0, s.model)).weak(),
    );
    if !s.reason.is_empty() {
        ui.add(egui::Label::new(egui::RichText::new(&s.reason).italics()).wrap());
    }
    ui.add_space(6.0);
    // The two covers side by side, as the Lookup view shows them.
    let w = ((ui.available_width() - 12.0) / 2.0).clamp(80.0, 240.0);
    let h = w * 1.42;
    let local_pages = review.as_ref().map_or(0, |r| r.local_pages);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            crate::tools::cover(app, ui, s.gallery_id, egui::vec2(w, h));
            ui.weak(format!("Yours · {local_pages} pages"));
        });
        if let (Some(r), Some(i)) = (&review, pick) {
            let thumb = pandeh_lookup::llm::cover_url(r, i).unwrap_or_default();
            app.fetch_lookup_cover(ctx, thumb.clone());
            ui.vertical(|ui| {
                match app.lookup.covers.get(&thumb) {
                    Some(Some(tex)) => {
                        let size = tex.size_vec2();
                        let scale = (w / size.x).min(h / size.y);
                        ui.image((tex.id(), size * scale));
                    }
                    Some(None) => {
                        ui.add_sized([w, h], crate::widgets::Spinner::new());
                    }
                    None => {
                        ui.add_sized([w, h], egui::Label::new("No cover known"));
                    }
                }
                let pages = r.candidates[i]
                    .listing
                    .as_ref()
                    .map(|l| l.pages)
                    .or(r.metadata.as_ref().filter(|_| i == 0).map(|m| m.pages))
                    .unwrap_or(0);
                ui.weak(if pages > 0 {
                    format!("Result {} · {pages} pages", i + 1)
                } else {
                    format!("Result {}", i + 1)
                });
            });
        }
    });
    if let Some(r) = &review {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(format!("All {} search results", r.candidates.len()))
            .id_salt("ai-cands")
            .default_open(true)
            .show(ui, |ui| {
                let tip = "On the gallery picked: its number links that result, Q none of them";
                for (i, c) in r.candidates.iter().enumerate() {
                    let text = if Some(i) == pick {
                        egui::RichText::new(format!("{}. {}", i + 1, c.title)).strong()
                    } else {
                        egui::RichText::new(format!("{}. {}", i + 1, c.title))
                    };
                    ui.add(
                        egui::Hyperlink::from_label_and_url(text.small(), &c.url)
                            .open_in_new_tab(true),
                    )
                    .on_hover_text(tip);
                }
            });
    } else {
        ui.colored_label(
            crate::lookup_ui::WARN,
            "No longer waiting for review (decided meanwhile).",
        );
    }
    ui.add_space(6.0);
    if s.state == "new" {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Accept").on_hover_text("Enter. As the Review list's own buttons: links the result (or skips the gallery, for none of them); Tools → Undo takes it back").clicked() {
                *act = Some((s.clone(), true));
            }
            if ui.button("Dismiss").on_hover_text("Delete. Leaves the gallery waiting for review, for you to decide").clicked() {
                *act = Some((s.clone(), false));
            }
            if ui.button("Pages").on_hover_text("Your copy's pages as thumbnails; closing the reader comes back here").clicked() && app.read_gallery(s.gallery_id) {
                if let Some(reader) = app.reader.as_mut() {
                    reader.grid = true;
                }
            }
        });
        // Your own link instead, as the Review list's None of these: linked, its tags fetched.
        if let Some(r) = &review {
            if app.ai.own_link.0 != s.gallery_id {
                app.ai.own_link = (s.gallery_id, String::new());
            }
            let mut save = None;
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut app.ai.own_link.1).hint_text("Or the right gallery's link").desired_width(ui.available_width() - 80.0));
                let typed = app.ai.own_link.1.trim().to_string();
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.add_enabled(!typed.is_empty(), egui::Button::new("Save link")).on_hover_text("Links this gallery to that page in place of the model's pick, and fetches its tags (as None of these in the Review list). Tools → Undo takes it back").clicked() || enter)
                    && !typed.is_empty()
                {
                    save = Some(typed);
                }
            });
            if let Some(url) = save {
                app.decide(ctx, r, crate::lookup_ui::Decision::Link(url.clone()));
                // The model's pick taken after all, or yours instead of it.
                let right = s
                    .choice
                    .as_ref()
                    .is_some_and(|(u, _)| u.trim_end_matches('/') == url.trim_end_matches('/'));
                let _ = llm::set_state(
                    &app.conn,
                    s.gallery_id,
                    TASK_REVIEW,
                    if right { "accepted" } else { "dismissed" },
                );
                app.ai.own_link.1.clear();
                app.ai.detail = None;
                app.ai_refresh();
            }
        }
    } else {
        ui.weak(match s.state.as_str() {
            "accepted" => "Accepted.",
            "dismissed" => "Dismissed.",
            _ => "Decided in the Review list meanwhile.",
        });
    }
}

/// A gallery's first file names and (`picture`) its cover, as a small JPEG.
fn gallery_bits(
    conn: &pandeh_core::rusqlite::Connection,
    roots: &HashMap<i64, std::path::PathBuf>,
    gid: i64,
    names: usize,
    picture: Option<u32>,
) -> anyhow::Result<(Vec<String>, Option<Vec<u8>>)> {
    let (root_id, rel, kind, cover): (i64, String, i64, i64) = conn.query_row(
        "SELECT root_id, path, kind, cover_page FROM galleries WHERE id=?1",
        [gid],
        |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?)),
    )?;
    let files: Vec<String> = {
        let mut st =
            conn.prepare("SELECT filename FROM pages WHERE gallery_id=?1 ORDER BY idx LIMIT ?2")?;
        let rows = st.query_map(pandeh_core::rusqlite::params![gid, names as i64], |x| {
            x.get(0)
        })?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let mut pic = None;
    if let Some(side) = picture {
        let cover_name: Option<String> = conn
            .query_row(
                "SELECT filename FROM pages WHERE gallery_id=?1 AND idx=?2",
                [gid, cover],
                |x| x.get(0),
            )
            .ok();
        pic = roots
            .get(&root_id)
            .zip(cover_name)
            .and_then(|(root, name)| {
                pandeh_core::io::read_page(&pandeh_core::io::PageSource::new(
                    root, &rel, kind, &name,
                ))
                .ok()
            })
            .and_then(|b| llm::picture(&b, side));
    }
    Ok((files, pic))
}

/// A page from a third of the way in (past the cover and the first pages, short of credits
/// at the end), large enough for its speech to be read.
fn inside_page(
    conn: &pandeh_core::rusqlite::Connection,
    roots: &HashMap<i64, std::path::PathBuf>,
    gid: i64,
    side: u32,
) -> Option<Vec<u8>> {
    let (root_id, rel, kind, pages): (i64, String, i64, i64) = conn
        .query_row(
            "SELECT root_id, path, kind, page_count FROM galleries WHERE id=?1",
            [gid],
            |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?)),
        )
        .ok()?;
    let at = if pages > 2 {
        (pages / 3).max(1)
    } else {
        pages - 1
    }
    .max(0);
    let name: String = conn
        .query_row(
            "SELECT filename FROM pages WHERE gallery_id=?1 ORDER BY idx LIMIT 1 OFFSET ?2",
            [gid, at],
            |x| x.get(0),
        )
        .ok()?;
    let bytes = pandeh_core::io::read_page(&pandeh_core::io::PageSource::new(
        roots.get(&root_id)?,
        &rel,
        kind,
        &name,
    ))
    .ok()?;
    llm::picture(&bytes, side)
}

/// Ask, count failures (three in a row stop the run), and save the answer.
#[allow(clippy::too_many_arguments)]
fn ask_and_save(
    conn: &pandeh_core::rusqlite::Connection,
    ep: &Endpoint,
    system: &str,
    question: &str,
    pictures: &[Vec<u8>],
    task: &str,
    what: &str,
    failures: &mut usize,
    stop: &AtomicBool,
    make: impl FnOnce(&serde_json::Value) -> Suggestion,
) -> anyhow::Result<bool> {
    match llm::ask_until(ep, system, question, pictures, stop) {
        Ok(answer) => {
            *failures = 0;
            llm::save(conn, task, &make(&answer))?;
            Ok(true)
        }
        // Stopped: not a failure.
        Err(_) if stop.load(Ordering::SeqCst) => Ok(false),
        Err(e) => {
            *failures += 1;
            pandeh_core::log::warn("ai", format!("AI check: no suggestion for {what}: {e:#}"));
            // The server down, or the model refusing every time: stop rather than go through them all.
            if *failures >= 3 {
                anyhow::bail!("three questions in a row went unanswered, the last: {e:#}");
            }
            Ok(false)
        }
    }
}

/// Step 2: a better name for each gallery no site found.
fn not_found_pass(
    db_path: &std::path::Path,
    ep: &Endpoint,
    roots: &HashMap<i64, std::path::PathBuf>,
    stop: &AtomicBool,
    progress: &Mutex<(usize, usize)>,
    ctx: &egui::Context,
) -> anyhow::Result<()> {
    let conn = pandeh_core::db::open(db_path)?;
    let tuning = llm::Tuning::load(&conn);
    let todo: Vec<llm::NotFound> = llm::not_found(&conn)?
        .into_iter()
        .filter(|n| {
            !llm::suggested(&conn, n.gallery_id, llm::TASK_NOT_FOUND, &ep.model).unwrap_or(false)
        })
        .collect();
    let activity = pandeh_core::log::begin(
        "ai",
        format!(
            "AI check: {} galleries not found, with {}",
            todo.len(),
            ep.model
        ),
    );
    let system = llm::system_for(&conn, llm::TASK_NOT_FOUND);
    let (mut failures, mut done) = (0, 0);
    for (i, n) in todo.iter().enumerate() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        *progress.lock().unwrap_or_else(|e| e.into_inner()) = (i, todo.len());
        activity.set(format!("AI check: {} of {} not found", i + 1, todo.len()));
        ctx.request_repaint();
        let (files, cover) = gallery_bits(
            &conn,
            roots,
            n.gallery_id,
            8,
            ep.pictures.then_some(tuning.cover_px),
        )?;
        let question = llm::not_found_question(n, &files, cover.is_some());
        let pictures: Vec<Vec<u8>> = cover.into_iter().collect();
        if ask_and_save(
            &conn,
            ep,
            &system,
            &question,
            &pictures,
            llm::TASK_NOT_FOUND,
            &n.folder_name,
            &mut failures,
            stop,
            |a| llm::not_found_answer(n, a, &ep.model, pandeh_core::now_ms()),
        )? {
            done += 1;
        }
    }
    *progress.lock().unwrap_or_else(|e| e.into_inner()) = (todo.len(), todo.len());
    pandeh_core::log::info(
        "ai",
        format!("AI check: {done} suggestions for galleries not found"),
    );
    Ok(())
}

/// Step 3: for each duplicate group, which copy to keep, or not duplicates.
fn dupes_pass(
    db_path: &std::path::Path,
    ep: &Endpoint,
    roots: &HashMap<i64, std::path::PathBuf>,
    groups: Option<Vec<pandeh_core::dupes::Group>>,
    stop: &AtomicBool,
    progress: &Mutex<(usize, usize)>,
    ctx: &egui::Context,
) -> anyhow::Result<()> {
    let conn = pandeh_core::db::open(db_path)?;
    let tuning = llm::Tuning::load(&conn);
    let activity = pandeh_core::log::begin("ai", "AI check: finding the duplicate groups");
    let groups = match groups {
        Some(g) => g,
        None => pandeh_core::dupes::find(&conn, 6)?,
    };
    let todo: Vec<pandeh_core::dupes::Group> = groups
        .into_iter()
        .filter(|g| {
            g.ids.len() >= 2
                && !llm::suggested(
                    &conn,
                    *g.ids.iter().min().unwrap_or(&0),
                    llm::TASK_DUPES,
                    &ep.model,
                )
                .unwrap_or(false)
        })
        .collect();
    activity.set(format!(
        "AI check: {} duplicate groups, with {}",
        todo.len(),
        ep.model
    ));
    let (system, apart, prefer) = (
        llm::system_for(&conn, llm::TASK_DUPES),
        llm::editions_apart(&conn),
        pandeh_core::dupes::Prefer::load(&conn),
    );
    let (mut failures, mut done) = (0, 0);
    for (i, g) in todo.iter().enumerate() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        *progress.lock().unwrap_or_else(|e| e.into_inner()) = (i, todo.len());
        activity.set(format!(
            "AI check: {} of {} duplicate groups",
            i + 1,
            todo.len()
        ));
        ctx.request_repaint();
        let mut ids = g.ids.clone();
        ids.sort_unstable();
        let copies = llm::copies(&conn, &ids)?;
        if copies.len() < 2 {
            continue;
        }
        // What the site's version history says of a pair.
        let pair = if copies.len() == 2 {
            match pandeh_core::chain::pair(&conn, copies[0].gallery_id, copies[1].gallery_id)
                .ok()
                .flatten()
            {
                Some(pandeh_core::chain::Pair::BNewer) => {
                    Some("copy 2 is a newer version of copy 1")
                }
                Some(pandeh_core::chain::Pair::ANewer) => {
                    Some("copy 1 is a newer version of copy 2")
                }
                Some(pandeh_core::chain::Pair::Same) => Some("both are linked to the same version"),
                None => None,
            }
        } else {
            None
        };
        // The same files need no pictures (the model only misreads them); look-alikes get
        // their covers, then a page from inside each, where the speech shows the language
        // (a translation shares the original's cover). In order or none: a gap would pair
        // a picture with the wrong copy.
        let mut pictures = Vec::new();
        let (mut covers, mut inside) = (0, 0);
        if ep.pictures && !g.exact {
            for c in copies.iter().take(4) {
                match gallery_bits(&conn, roots, c.gallery_id, 0, Some(tuning.cover_px))?.1 {
                    Some(p) => pictures.push(p),
                    None => break,
                }
            }
            covers = pictures.len();
            for c in copies.iter().take(if tuning.inside { covers } else { 0 }) {
                match inside_page(&conn, roots, c.gallery_id, tuning.page_px) {
                    Some(p) => pictures.push(p),
                    None => break,
                }
            }
            inside = pictures.len() - covers;
        }
        let question =
            llm::dupes_question(&copies, g.exact, &g.reasons, pair, covers, inside, &prefer);
        if ask_and_save(
            &conn,
            ep,
            &system,
            &question,
            &pictures,
            llm::TASK_DUPES,
            &copies[0].folder_name,
            &mut failures,
            stop,
            |a| {
                llm::dupes_answer(
                    &copies,
                    g.exact,
                    a,
                    &ep.model,
                    pandeh_core::now_ms(),
                    apart,
                    &prefer,
                )
            },
        )? {
            done += 1;
        }
    }
    *progress.lock().unwrap_or_else(|e| e.into_inner()) = (todo.len(), todo.len());
    pandeh_core::log::info(
        "ai",
        format!("AI check: {done} suggestions for duplicate groups"),
    );
    Ok(())
}

/// The side panel's title line: the gallery, a click shows it in the library.
fn title_line(app: &mut App, ui: &mut egui::Ui, gid: i64) {
    let title = app
        .card(gid)
        .map(|c| app.shown_title(&c.g))
        .unwrap_or_else(|| format!("Gallery {gid}"));
    if ui
        .add(
            egui::Label::new(egui::RichText::new(&title).strong())
                .wrap()
                .sense(egui::Sense::click()),
        )
        .on_hover_text("Click to show it in the library")
        .clicked()
    {
        app.show_in_library(gid);
    }
}

fn sure_line(ui: &mut egui::Ui, s: &Suggestion) {
    ui.label(
        egui::RichText::new(format!("{:.0}% sure · {}", s.confidence * 100.0, s.model)).weak(),
    );
    if !s.reason.is_empty() {
        ui.add(egui::Label::new(egui::RichText::new(&s.reason).italics()).wrap());
    }
}

fn decided_line(ui: &mut egui::Ui, s: &Suggestion, elsewhere: &str) {
    ui.weak(match s.state.as_str() {
        "accepted" => "Accepted.".to_string(),
        "dismissed" => "Dismissed.".to_string(),
        _ => format!("{elsewhere}."),
    });
}

/// Step 2's suggestion: the folder name, the name to search by (editable before accepting).
fn not_found_details(
    app: &mut App,
    ui: &mut egui::Ui,
    s: &Suggestion,
    act: &mut Option<(Suggestion, bool)>,
) {
    let gid = s.gallery_id;
    title_line(app, ui, gid);
    if let Some(n) = app.ai.lost.get(&gid).cloned() {
        ui.weak(format!("Folder name: {}", n.folder_name));
        let sites: Vec<&str> = n
            .sites
            .iter()
            .map(|x| pandeh_lookup::provider(x).map_or(x.as_str(), |p| p.name()))
            .collect();
        ui.weak(format!(
            "{} pages · not found on {}",
            n.pages,
            sites.join(", ")
        ));
    }
    ui.add_space(4.0);
    match &s.choice {
        Some((_, name)) if s.state == "new" => {
            ui.label("The model suggests searching by:");
            if app.ai.edit_name.as_ref().is_none_or(|(g, _)| *g != gid) {
                app.ai.edit_name = Some((gid, name.clone()));
            }
            if let Some((_, text)) = app.ai.edit_name.as_mut() {
                ui.add(
                    egui::TextEdit::multiline(text)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                )
                .on_hover_text(
                    "Change it if you like before accepting: what's here is searched for",
                );
            }
        }
        Some((_, name)) => {
            ui.label(format!("Search by: {name}"));
        }
        None => {
            ui.label("The model found no better name to search by.");
        }
    }
    sure_line(ui, s);
    ui.add_space(6.0);
    let w = ui.available_width().clamp(80.0, 240.0);
    crate::tools::cover(app, ui, gid, egui::vec2(w, w * 1.42));
    ui.add_space(6.0);
    if s.state == "new" {
        ui.horizontal_wrapped(|ui| {
            let (label, tip) = if s.choice.is_some() {
                ("Search by this name", "Enter. Searches again on the sites that found nothing, by this name instead of the folder name (the folder isn't renamed); what's found comes back through Review. Tools → Undo takes it back")
            } else {
                ("Leave it", "Enter. Takes it off this list; nothing changes")
            };
            if ui.button(label).on_hover_text(tip).clicked() {
                *act = Some((s.clone(), true));
            }
            if ui.button("Dismiss").on_hover_text("Delete. Leaves it as it is, not found").clicked() {
                *act = Some((s.clone(), false));
            }
            if ui.button("Pages").on_hover_text("Its pages as thumbnails; closing the reader comes back here").clicked() && app.read_gallery(gid) {
                if let Some(reader) = app.reader.as_mut() {
                    reader.grid = true;
                }
            }
        });
    } else {
        decided_line(ui, s, "Found, searched again or linked meanwhile");
    }
}

/// Step 3's suggestion: the copies side by side, the one to keep marked.
fn dupes_details(
    app: &mut App,
    ui: &mut egui::Ui,
    s: &Suggestion,
    act: &mut Option<(Suggestion, bool)>,
) {
    let (ids, keep) = llm::dupes_group(s);
    if app
        .ai
        .copies
        .as_ref()
        .is_none_or(|(g, _)| *g != s.gallery_id)
    {
        app.ai.copies = Some((
            s.gallery_id,
            llm::copies(&app.conn, &ids).unwrap_or_default(),
        ));
    }
    let copies = app
        .ai
        .copies
        .as_ref()
        .map(|c| c.1.clone())
        .unwrap_or_default();
    match keep {
        Some(k) => {
            let n = copies
                .iter()
                .position(|c| c.gallery_id == k)
                .map_or(String::new(), |i| format!(" {}", i + 1));
            ui.label(egui::RichText::new(format!("Keep copy{n} of {}", copies.len())).strong());
        }
        None => {
            ui.label(
                egui::RichText::new(format!("Not duplicates: {} galleries", copies.len())).strong(),
            );
        }
    }
    sure_line(ui, s);
    ui.add_space(6.0);
    // Side by side within the panel's width, gaps included: wider than that, the panel
    // widened to fit, and the next frame's copies widened with it (growing on each group).
    let across = copies.len().clamp(1, 3) as f32;
    let avail = ui.available_width();
    let w = ((avail - ui.spacing().item_spacing.x * (across - 1.0) - 2.0) / across)
        .floor()
        .clamp(80.0, 200.0)
        .min(avail);
    ui.horizontal_wrapped(|ui| {
        for (i, c) in copies.iter().enumerate() {
            ui.vertical(|ui| {
                ui.set_width(w);
                crate::tools::cover(app, ui, c.gallery_id, egui::vec2(w, w * 1.42));
                let kept = keep == Some(c.gallery_id);
                let head = format!(
                    "{}. {}",
                    i + 1,
                    if kept {
                        "keep"
                    } else if keep.is_some() {
                        "to the delete queue"
                    } else {
                        ""
                    }
                );
                ui.label(egui::RichText::new(head).color(if kept {
                    crate::lookup_ui::GOOD
                } else {
                    ui.visuals().weak_text_color()
                }))
                .on_hover_text(format!(
                    "{0} keeps this copy, Ctrl+{0} hides it (Tools → Undo takes either back)",
                    i + 1
                ));
                if ui
                    .add(
                        egui::Label::new(egui::RichText::new(&c.folder_name).small())
                            .wrap()
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text("Click to show it in the library")
                    .clicked()
                {
                    app.show_in_library(c.gallery_id);
                }
                ui.weak(format!(
                    "{} pages · {:.1} MB · {}",
                    c.pages,
                    c.size as f64 / 1_048_576.0,
                    if c.archive { "archive" } else { "folder" }
                ));
                ui.weak(format!(
                    "files {} · added {}",
                    llm::ymd(c.file_date),
                    llm::ymd(c.added_at)
                ));
                ui.weak(match (c.linked, c.older_version) {
                    (true, true) => "linked · the site has a newer version",
                    (true, false) => "linked to the site",
                    _ => "not linked",
                });
            });
        }
    });
    ui.add_space(6.0);
    if s.state == "new" {
        ui.horizontal_wrapped(|ui| {
            let (label, tip) = match keep {
                Some(_) => ("Keep that copy", "Enter. As the Dupe Checker's Keep: the others' tags, collections and links move to it, and they go to the delete queue (nothing is deleted yet). Tools → Undo takes it back"),
                None => ("Not duplicates", "Enter. As the Dupe Checker's Not duplicates: never grouped again. Tools → Undo takes it back"),
            };
            if ui.button(label).on_hover_text(tip).clicked() {
                *act = Some((s.clone(), true));
            }
            if ui.button("Dismiss").on_hover_text("Delete. Leaves the group in the Dupe Checker, for you").clicked() {
                *act = Some((s.clone(), false));
            }
            if ui.button("Compare").on_hover_text("Opens the group in the Dupe Checker, page by page").clicked() {
                let at = app.tools.dupes.as_ref().and_then(|l| {
                    l.iter().position(|g| {
                        let mut x = g.ids.clone();
                        x.sort_unstable();
                        x == ids
                    })
                });
                app.open_dupe_checker(crate::dupes_ui::DupeTab::Galleries);
                if let Some(at) = at {
                    let ctx = ui.ctx().clone();
                    app.open_compare(&ctx, at);
                    app.doubles.back_to_ai = app.doubles.compare.is_some();
                }
            }
        });
    } else {
        decided_line(ui, s, "Decided in the Dupe Checker meanwhile");
    }
}

/// Several picked: what can be done to all of them.
fn picked_details(
    ui: &mut egui::Ui,
    step: Step,
    these: &[Suggestion],
    act: &mut Option<(Vec<Suggestion>, bool)>,
    again: &mut Option<Again>,
) {
    let waiting: Vec<Suggestion> = these.iter().filter(|s| s.state == "new").cloned().collect();
    let unchosen = waiting.iter().filter(|s| s.choice.is_none()).count();
    let (chosen_label, unchosen_label) = step.kinds();
    ui.label(egui::RichText::new(format!("{} picked", these.len())).strong());
    ui.weak(format!(
        "{} waiting for you: {} {}, {unchosen} {}. {}",
        waiting.len(),
        waiting.len() - unchosen,
        chosen_label.to_lowercase(),
        unchosen_label.to_lowercase(),
        if these.len() > waiting.len() {
            format!("{} decided already.", these.len() - waiting.len())
        } else {
            String::new()
        }
    ));
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!waiting.is_empty(), egui::Button::new(format!("Accept{}", count(waiting.len())))).on_hover_text("Enter. Each as you would by hand; Tools → Undo takes each back").clicked() {
            *act = Some((waiting.clone(), true));
        }
        if ui.add_enabled(!waiting.is_empty(), egui::Button::new(format!("Dismiss{}", count(waiting.len())))).on_hover_text("Delete. Leaves them for you").clicked() {
            *act = Some((waiting.clone(), false));
        }
        let redo: Vec<i64> = these.iter().filter(|s| s.state != "accepted").map(|s| s.gallery_id).collect();
        if ui.add_enabled(!redo.is_empty(), egui::Button::new(format!("Ask again{}", count(redo.len())))).on_hover_text("Forgets these suggestions (not accepted ones) and asks the model about them again now").clicked() {
            *again = Some(Again::These(redo));
        }
    });
    ui.add_space(4.0);
    ui.weak("Ctrl or Shift click to pick more, Ctrl+A for all shown, Esc to clear.");
}

/// The list's columns for a step.
fn columns(step: Step) -> [crate::widgets::Col; 6] {
    use crate::widgets::Col;
    match step {
        Step::Review => [
            Col {
                label: "Sure",
                width: 56.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Yours",
                width: 300.0,
                flex: true,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "Pages",
                width: 80.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Proposed",
                width: 300.0,
                flex: false,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "Lookup",
                width: 64.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Model",
                width: 150.0,
                flex: false,
                sort: Some(true),
                hide: true,
            },
        ],
        Step::NotFound => [
            Col {
                label: "Sure",
                width: 56.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Folder name",
                width: 300.0,
                flex: true,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "Pages",
                width: 60.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Search by",
                width: 320.0,
                flex: false,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "Not found on",
                width: 110.0,
                flex: false,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "Model",
                width: 150.0,
                flex: false,
                sort: Some(true),
                hide: true,
            },
        ],
        Step::Dupes => [
            Col {
                label: "Sure",
                width: 56.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Copies",
                width: 300.0,
                flex: true,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "How many",
                width: 70.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Keep",
                width: 300.0,
                flex: false,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "Why",
                width: 260.0,
                flex: false,
                sort: Some(true),
                hide: false,
            },
            Col {
                label: "Model",
                width: 150.0,
                flex: false,
                sort: Some(true),
                hide: true,
            },
        ],
    }
}

/// Each suggestion's line: its cells and the keys its columns sort by.
fn rows_for(app: &mut App, step: Step, list: &[Suggestion], ui: &egui::Ui) -> Vec<Row> {
    let text = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let warn = crate::lookup_ui::WARN;
    // Sorted after every name ("none of them" and the like).
    let last = || "\u{10FFFF}".to_string();
    let mut out = Vec::new();
    for s in list {
        let tone = if s.confidence >= 0.85 {
            crate::lookup_ui::GOOD
        } else if s.confidence >= 0.6 {
            text
        } else {
            warn
        };
        let sure = (format!("{:.0}%", s.confidence * 100.0), tone);
        let title = app
            .card(s.gallery_id)
            .map(|c| app.shown_title(&c.g))
            .unwrap_or_else(|| format!("Gallery {}", s.gallery_id));
        let (cells, keys) = match step {
            Step::Review => {
                let f = app.ai.facts.get(&s.gallery_id).copied().unwrap_or_default();
                let (pages, pages_tone) = match f.proposed_pages {
                    Some(p) if p != f.pages => (format!("{} / {p}", f.pages), warn),
                    _ if f.pages > 0 => (f.pages.to_string(), text),
                    _ => (String::new(), text),
                };
                let proposed = s.choice.as_ref().map(|c| c.1.clone());
                (
                    vec![
                        sure,
                        (title.clone(), text),
                        (pages, pages_tone),
                        (
                            proposed
                                .clone()
                                .unwrap_or_else(|| "none of the results".into()),
                            if proposed.is_some() { text } else { weak },
                        ),
                        (
                            if f.score > 0.0 {
                                format!("{:.0}%", f.score * 100.0)
                            } else {
                                String::new()
                            },
                            weak,
                        ),
                    ],
                    vec![
                        Key::Num(s.confidence),
                        Key::Text(title.to_lowercase()),
                        // Those whose picked result differs most first, high to low.
                        Key::Num(
                            f.proposed_pages
                                .map_or(-1.0, |p| (p - f.pages).abs() as f64),
                        ),
                        Key::Text(proposed.map_or_else(last, |p| p.to_lowercase())),
                        Key::Num(f.score),
                    ],
                )
            }
            Step::NotFound => {
                let n = app.ai.lost.get(&s.gallery_id);
                let folder = n.map_or(title.clone(), |n| n.folder_name.clone());
                let pages = n.map_or(0, |n| n.pages);
                let sites = n.map_or(String::new(), |n| {
                    n.sites
                        .iter()
                        .map(|x| pandeh_lookup::provider(x).map_or(x.as_str(), |p| p.name()))
                        .collect::<Vec<_>>()
                        .join(", ")
                });
                let name = s.choice.as_ref().map(|c| c.1.clone());
                (
                    vec![
                        sure,
                        (folder.clone(), text),
                        (
                            if pages > 0 {
                                pages.to_string()
                            } else {
                                String::new()
                            },
                            text,
                        ),
                        (
                            name.clone().unwrap_or_else(|| "no better name".into()),
                            if name.is_some() { text } else { weak },
                        ),
                        (sites.clone(), weak),
                    ],
                    vec![
                        Key::Num(s.confidence),
                        Key::Text(folder.to_lowercase()),
                        Key::Num(pages as f64),
                        Key::Text(name.map_or_else(last, |p| p.to_lowercase())),
                        Key::Text(sites),
                    ],
                )
            }
            Step::Dupes => {
                let (ids, keep) = llm::dupes_group(s);
                let names: Vec<String> = ids
                    .iter()
                    .map(|g| {
                        app.card(*g)
                            .map(|c| app.shown_title(&c.g))
                            .unwrap_or_else(|| format!("gallery #{g}"))
                    })
                    .collect();
                let joined = names.join("  /  ");
                let kept = keep
                    .and_then(|k| ids.iter().position(|g| *g == k))
                    .map(|i| format!("{}. {}", i + 1, names[i]));
                (
                    vec![
                        sure,
                        (joined.clone(), text),
                        (ids.len().to_string(), text),
                        (
                            kept.clone().unwrap_or_else(|| "not duplicates".into()),
                            if kept.is_some() { text } else { weak },
                        ),
                        (s.reason.clone(), weak),
                    ],
                    vec![
                        Key::Num(s.confidence),
                        Key::Text(joined.to_lowercase()),
                        Key::Num(ids.len() as f64),
                        Key::Text(kept.map_or_else(last, |p| p.to_lowercase())),
                        Key::Text(s.reason.to_lowercase()),
                    ],
                )
            }
        };
        // The model that made it (hidden at first).
        let (mut cells, mut keys) = (cells, keys);
        cells.push((s.model.clone(), weak));
        keys.push(Key::Text(s.model.to_lowercase()));
        // Decided ones (seen under All and Decided) dimmed, with a mark for how.
        if s.state != "new" {
            let mark = match s.state.as_str() {
                "accepted" => "✔",
                "dismissed" => "✖",
                _ => "–",
            };
            cells[0].0 = format!("{mark} {}", cells[0].0);
            for c in &mut cells {
                c.1 = weak;
            }
        }
        out.push(Row {
            s: s.clone(),
            cells,
            keys,
        });
    }
    out
}

/// The view, in place of the library.
pub fn view(app: &mut App, ui: &mut egui::Ui) {
    app.ai_load();
    let ctx = ui.ctx().clone();
    let running = app.ai.running.load(Ordering::SeqCst);
    if app
        .ai
        .list_read
        .is_none_or(|t| t.elapsed() > Duration::from_secs(if running { 3 } else { 30 }))
    {
        app.ai_refresh();
    }
    if running {
        ctx.request_repaint_after(Duration::from_secs(1));
    } else if !app.ai.queued.is_empty() {
        let next = app.ai.queued.remove(0);
        app.ai_run(&ctx, next);
    }
    let step = app.ai.step;
    let task = step.task();
    let all = app.ai.lists.get(task).cloned().unwrap_or_default();
    let show = app.ai.show;
    let shown: Vec<Suggestion> = all.iter().filter(|s| show.keeps(s)).cloned().collect();
    let mut rows = rows_for(app, step, &shown, ui);
    let spec = columns(step);
    let cols_id: &'static str = match step {
        Step::Review => "ai-review",
        Step::NotFound => "ai-notfound",
        Step::Dupes => "ai-dupes",
    };
    if let Some((col, high_first)) = app.cols.get(cols_id).and_then(|c| c.sort) {
        rows.sort_by(|a, b| {
            a.keys[col]
                .partial_cmp(&b.keys[col])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // Names A to Z, numbers high to low, as the Review list does.
        if high_first != (spec[col].sort == Some(true)) {
            rows.reverse();
        }
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.s.gallery_id).collect();
    app.ai.picked.retain(|g| ids.contains(g));
    if app.ai.selected.is_none_or(|g| !ids.contains(&g)) {
        app.ai.selected = ids.first().copied();
    }
    let at = ids.iter().position(|g| Some(*g) == app.ai.selected);
    // What Enter and Delete act on: the picked ones, else the one at the side.
    let targets = |app: &App| -> Vec<Suggestion> {
        if app.ai.picked.len() > 1 {
            rows.iter()
                .filter(|r| app.ai.picked.contains(&r.s.gallery_id) && r.s.state == "new")
                .map(|r| r.s.clone())
                .collect()
        } else {
            at.map(|i| &rows[i].s)
                .filter(|s| s.state == "new")
                .cloned()
                .into_iter()
                .collect()
        }
    };
    let mut act: Option<(Vec<Suggestion>, bool)> = None;
    let mut again: Option<Again> = None;
    let mut moved = false;
    // ↑ ↓ (Page Up, Page Down, Home, End) move, Shift with them picks along, Ctrl+A picks
    // all shown, Esc clears, Enter accepts, Delete dismisses. Not while typing (a name
    // being edited) or on the Statistics page.
    let typing = ctx.memory(|m| m.focused().is_some());
    if !typing
        && !app.ai.stats_open
        && !app.org.typing
        && !app.tools.open
        && !app.tools.settings_open
        && app.reader.is_none()
        && !ids.is_empty()
    {
        let (up, down, pgup, pgdn, home, end, enter, del, esc, all_keys, shift) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::PageUp),
                i.key_pressed(egui::Key::PageDown),
                i.key_pressed(egui::Key::Home),
                i.key_pressed(egui::Key::End),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Delete),
                i.key_pressed(egui::Key::Escape),
                i.modifiers.command && i.key_pressed(egui::Key::A),
                i.modifiers.shift,
            )
        });
        let here = at.unwrap_or(0);
        let last = ids.len() - 1;
        let to = if up {
            here.saturating_sub(1)
        } else if down {
            (here + 1).min(last)
        } else if pgup {
            here.saturating_sub(15)
        } else if pgdn {
            (here + 15).min(last)
        } else if home {
            0
        } else if end {
            last
        } else {
            here
        };
        if to != here || ((up || down || pgup || pgdn || home || end) && at.is_none()) {
            if shift {
                let from = app
                    .ai
                    .anchor
                    .and_then(|a| ids.iter().position(|g| *g == a))
                    .unwrap_or(here);
                app.ai.anchor.get_or_insert(ids[here]);
                let (lo, hi) = (from.min(to), from.max(to));
                app.ai.picked = ids[lo..=hi].iter().copied().collect();
            } else {
                app.ai.picked.clear();
                app.ai.anchor = Some(ids[to]);
            }
            app.ai.selected = Some(ids[to]);
            moved = true;
        }
        if all_keys {
            app.ai.picked = ids.iter().copied().collect();
        }
        if esc {
            app.ai.picked.clear();
        }
        if enter || del {
            let t = targets(app);
            if !t.is_empty() {
                act = Some((t, enter));
            }
        }
        // A number takes that result, or keeps that copy; Q takes none of them. As the model
        // says, it accepts its suggestion; otherwise it is your own decision instead.
        // Ctrl with a number hides that copy, as in the Dupe Checker.
        let hidden = match (step, ui.input(crate::keys::hide_choice), &targets(app)[..]) {
            (Step::Dupes, Some(n), [s]) => hide_copy(app, &ctx, s, n),
            _ => false,
        };
        let own_choice = ui.input(crate::keys::choice);
        if hidden {
            next_after(app, &ids, at);
        } else if let (Some(choice), [s]) = (own_choice, &targets(app)[..]) {
            let own = match step {
                Step::Review => own_result(app, &ctx, s, choice),
                Step::Dupes => own_copy(app, &ctx, s, choice),
                Step::NotFound => Own::Nothing,
            };
            match own {
                Own::AsSuggested => act = Some((vec![s.clone()], true)),
                Own::Nothing => {}
                Own::Decided => next_after(app, &ids, at),
            }
        }
    }

    if !app.ai.stats_open {
        app.view_sidebar_key(&ctx);
    }
    if !app.ai.stats_open && app.ai.show_settings {
        crate::library::settings_side(ui, "ai_settings", SETTINGS, 380.0, |ui| {
            crate::library::settings_part(ui, "Model server", "", |ui| {
                server_settings(app, ui, &ctx)
            });
            let title = if llm::instructions_edited(&app.conn, step.task()) {
                "Instructions (your own)"
            } else {
                "Instructions"
            };
            crate::library::settings_part(ui, title, "", |ui| instructions_settings(app, ui, step));
        });
    }
    if !app.ai.stats_open {
        crate::library::side_or_bottom(&ctx, "ai_details", 460.0).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    if app.ai.picked.len() > 1 {
                        let these: Vec<Suggestion> = rows
                            .iter()
                            .filter(|r| app.ai.picked.contains(&r.s.gallery_id))
                            .map(|r| r.s.clone())
                            .collect();
                        picked_details(ui, step, &these, &mut act, &mut again);
                    } else {
                        match rows
                            .iter()
                            .find(|r| Some(r.s.gallery_id) == app.ai.selected)
                            .map(|r| r.s.clone())
                        {
                            Some(s) => {
                                let mut one: Option<(Suggestion, bool)> = None;
                                match step {
                                    Step::Review => review_details(app, ui, &ctx, &s, &mut one),
                                    Step::NotFound => not_found_details(app, ui, &s, &mut one),
                                    Step::Dupes => dupes_details(app, ui, &s, &mut one),
                                }
                                if let Some((s, accept)) = one {
                                    act = Some((vec![s], accept));
                                }
                            }
                            None => {
                                ui.weak("Pick a suggestion to see it here.");
                            }
                        }
                    }
                });
        });
    }

    egui::CentralPanel::default().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Back to library").clicked() {
                app.ai.open = false;
            }
            if !app.ai.stats_open
                && crate::library::settings_toggle(app, ui, SETTINGS, app.ai.show_settings)
            {
                app.toggle_sidebar();
            }
            ui.separator();
            // The steps, in the workflow's order, with what each has waiting to be asked about.
            for st in Step::ALL {
                // Waiting for you (as on the top bar's AI check), of how many the step has.
                let total = app.ai.to_ask.get(st.task()).copied();
                let waiting = app.ai.lists.get(st.task()).map_or(0, |l| l.iter().filter(|s| s.state == "new").count());
                let n = match total {
                    Some(t) if waiting > 0 => format!(" ({waiting} / {t})"),
                    Some(t) => format!(" (0 / {t})"),
                    None if waiting > 0 => format!(" ({waiting})"),
                    None => String::new(),
                };
                let tip = match total {
                    Some(t) => format!("{}\n\n{waiting} suggestions waiting for you, of {t} in this step (the rest not asked yet, or already settled). The top bar's AI check counts the waiting ones of every step.", st.hint()),
                    None => st.hint().to_string(),
                };
                if ui.selectable_label(!app.ai.stats_open && app.ai.step == st, format!("{}{n}", st.label())).on_hover_text(tip).clicked() {
                    if app.ai.step != st {
                        app.ai.step = st;
                        app.ai.selected = None;
                        app.ai.picked.clear();
                        app.ai.show = Show::Waiting;
                    }
                    app.ai.stats_open = false;
                }
            }
            ui.separator();
            if ui.selectable_label(app.ai.stats_open, "Statistics").on_hover_text("How the model's suggestions compare with what you decided yourself, and what came of the accepted ones").clicked() {
                app.ai.stats_open = true;
            }
        });
        if app.ai.stats_open {
            ui.separator();
            egui::ScrollArea::vertical().id_salt("ai-stats").auto_shrink([false, false]).show(ui, |ui| stats_page(app, ui));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if running {
                let (done, of) = *app.ai.progress.lock().unwrap_or_else(|e| e.into_inner());
                crate::widgets::spinner(ui);
                ui.label(format!("Asking the model ({}): {done} of {of}", app.ai.running_step.label()));
                run_metrics(ui, app.ai.run_started, done, of);
                // The time left counts down between answers.
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                if !app.ai.queued.is_empty() {
                    ui.weak(format!("then {}", app.ai.queued.iter().map(|s| s.label()).collect::<Vec<_>>().join(", ")));
                }
                if ui.button("Stop").on_hover_text("Stops at once (the question being asked is dropped, and the model server told so); the suggestions so far are kept. Steps waiting their turn are let go").clicked() {
                    app.ai.stop.store(true, Ordering::SeqCst);
                    app.ai.queued.clear();
                }
            } else {
                let what = match step {
                    Step::Review => "Asks the model about every gallery waiting for review that it hasn't answered for yet",
                    Step::NotFound => "Asks the model for a better name to search by for every gallery no site found, that it hasn't answered for yet",
                    Step::Dupes => "Asks the model about every duplicate group (the Dupe Checker's, or found now if it hasn't looked) that it hasn't answered for yet",
                };
                if ui
                    .add_enabled(!app.ai.model.trim().is_empty(), egui::Button::new("Check with the model"))
                    .on_hover_text(format!("{what}. A few seconds each, in the background"))
                    .on_disabled_hover_text("Choose a model first (AI check settings → Model server)")
                    .clicked()
                {
                    app.ai_run(&ctx, step);
                }
                // Forget suggestions so they're asked about again (after a model or
                // instructions change, say): accepted ones always stay.
                let count = |states: &[&str]| all.iter().filter(|s| states.contains(&s.state.as_str())).count();
                let waiting_n = count(&["new"]);
                let picked: Vec<i64> = if app.ai.picked.len() > 1 { app.ai.picked.iter().copied().collect() } else { app.ai.selected.into_iter().collect() };
                let picked: Vec<i64> = all.iter().filter(|s| picked.contains(&s.gallery_id) && s.state != "accepted").map(|s| s.gallery_id).collect();
                ui.add_enabled_ui(!app.ai.model.trim().is_empty(), |ui| {
                    ui.menu_button("Ask again", |ui| {
                        ui.weak("Forgets suggestions and asks the model about them afresh, now. Accepted ones stay, and so do dismissed ones unless picked: they're your verdicts on the model, kept for the statistics.");
                        ui.separator();
                        if ui.add_enabled(!picked.is_empty(), egui::Button::new(format!("The picked ones ({})", picked.len()))).clicked() {
                            again = Some(Again::These(picked.clone()));
                            ui.close();
                        }
                        if ui.add_enabled(waiting_n > 0, egui::Button::new(format!("All waiting for you ({waiting_n})"))).clicked() {
                            again = Some(Again::All);
                            ui.close();
                        }
                    })
                    .response
                    .on_hover_text("Forget this step's suggestions and ask again: the picked ones, or all waiting for you");
                });
            }
            if let Some(e) = app.ai.error.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                ui.colored_label(crate::lookup_ui::WARN, format!("Stopped: {e}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            egui::ComboBox::from_id_salt("ai-show").selected_text(format!("{} ({})", show.label(step), rows.len())).show_ui(ui, |ui| {
                for k in Show::ALL {
                    let n = all.iter().filter(|s| k.keeps(s)).count();
                    if k == Show::Decided {
                        ui.separator();
                    }
                    let text = if k.is_part() { format!("    {} ({n})", k.label(step)) } else { format!("{} ({n})", k.label(step)) };
                    ui.selectable_value(&mut app.ai.show, k, text).on_hover_text(k.hover());
                    if k == Show::All {
                        ui.separator();
                    }
                }
            });
            ui.separator();
            ui.label("Accept all at");
            ui.add(egui::Slider::new(&mut app.ai.threshold, 0.5..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
            let sure: Vec<Suggestion> = rows.iter().map(|r| &r.s).filter(|s| s.state == "new" && s.confidence >= app.ai.threshold as f64 - 1e-9).cloned().collect();
            if ui
                .add_enabled(!sure.is_empty(), egui::Button::new(format!("Accept{}", count(sure.len()))))
                .on_hover_text("Those shown at that confidence or more, each as if you had decided it by hand. Tools → Undo takes each back")
                .clicked()
            {
                act = Some((sure, true));
            }
        });
        ui.separator();
        // Column headings: click one to sort by it (again to turn it round), drag an edge
        // to resize; kept between runs as the Review list's are.
        let (places, _) = app.list_header(ui, cols_id, &spec);
        if rows.is_empty() {
            ui.add_space(8.0);
            ui.weak(if all.is_empty() { "No suggestions yet: choose a model and Check with the model." } else { "None of this kind." });
            return;
        }
        const ROW_H: f32 = 22.0;
        egui::ScrollArea::vertical().id_salt(("ai-list", step as u8)).auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for i in range {
                let r = &rows[i];
                let s = &r.s;
                let gid = s.gallery_id;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                let sel = crate::widgets::row_lit(app.ai.picked.len(), app.ai.picked.contains(&gid), Some(gid) == app.ai.selected);
                let cells: Vec<(String, f32, f32, Color32)> = r.cells.iter().zip(&places).map(|((t, c), (x, w))| (t.clone(), *x, *w, *c)).collect();
                crate::lookup_ui::paint_row(ui, rect, sel, crate::widgets::row_hovered(ui, &resp), &cells);
                if sel && moved && Some(gid) == app.ai.selected {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    if m.command {
                        // Ctrl+click: add or drop one, keeping the rest.
                        if app.ai.picked.is_empty() {
                            app.ai.picked.extend(app.ai.selected);
                        }
                        if !app.ai.picked.remove(&gid) {
                            app.ai.picked.insert(gid);
                        }
                        app.ai.anchor = Some(gid);
                    } else if m.shift {
                        // Shift+click: everything from the anchor to here.
                        let from = app.ai.anchor.or(app.ai.selected).and_then(|a| ids.iter().position(|g| *g == a)).unwrap_or(i);
                        let (lo, hi) = (from.min(i), from.max(i));
                        app.ai.picked = ids[lo..=hi].iter().copied().collect();
                    } else {
                        app.ai.picked.clear();
                        app.ai.anchor = Some(gid);
                    }
                    app.ai.selected = Some(gid);
                }
                if resp.double_clicked() && s.state == "new" {
                    act = Some((vec![s.clone()], true));
                }
                // Right click: on the picked ones when this row is one of them, else on this one.
                if resp.secondary_clicked() && !app.ai.picked.contains(&gid) {
                    app.ai.picked.clear();
                    app.ai.anchor = Some(gid);
                    app.ai.selected = Some(gid);
                }
                resp.context_menu(|ui| {
                    let these: Vec<Suggestion> =
                        if app.ai.picked.contains(&gid) { rows.iter().filter(|r| app.ai.picked.contains(&r.s.gallery_id)).map(|r| r.s.clone()).collect() } else { vec![s.clone()] };
                    let waiting: Vec<Suggestion> = these.iter().filter(|s| s.state == "new").cloned().collect();
                    let n = count;
                    if ui.add_enabled(!waiting.is_empty(), egui::Button::new(format!("Accept{}", n(waiting.len())))).on_hover_text("Enter. As you would by hand; Tools → Undo takes it back").clicked() {
                        act = Some((waiting.clone(), true));
                        ui.close();
                    }
                    if ui.add_enabled(!waiting.is_empty(), egui::Button::new(format!("Dismiss{}", n(waiting.len())))).on_hover_text("Delete. Leaves it waiting for review, for you to decide").clicked() {
                        act = Some((waiting.clone(), false));
                        ui.close();
                    }
                    let redo: Vec<i64> = these.iter().filter(|s| s.state != "accepted").map(|s| s.gallery_id).collect();
                    if ui.add_enabled(!redo.is_empty(), egui::Button::new(format!("Ask again{}", n(redo.len())))).on_hover_text("Forgets the suggestion and asks the model again now (after the run going on, if one is)").clicked() {
                        again = Some(Again::These(redo));
                        ui.close();
                    }
                    ui.separator();
                    let gids: Vec<i64> = these.iter().flat_map(|s| if step == Step::Dupes { llm::dupes_group(s).0 } else { vec![s.gallery_id] }).collect();
                    if ui.button(format!("Show in the library{}", n(gids.len()))).clicked() {
                        app.ai.open = false;
                        app.select_in_library(&gids);
                        ui.close();
                    }
                });
            }
        });
    });

    // While a run goes on (another step's, or this one's, which has already listed what it
    // asks about), the step is asked again once it's done.
    if let Some(a) = again {
        let n = match a {
            Again::These(ids) => llm::forget(&app.conn, task, &ids),
            Again::All => llm::forget_all(&app.conn, task, false),
        }
        .unwrap_or(0);
        app.ai.picked.clear();
        app.ai.waiting_counted = None;
        app.ai_refresh();
        if n > 0 && !app.ai.model.trim().is_empty() {
            if running {
                if !app.ai.queued.contains(&step) {
                    app.ai.queued.push(step);
                }
                app.status = Some(format!(
                    "{n} forgotten; {} asks about them again once the run going on is done.",
                    step.label()
                ));
            } else {
                app.status = Some(format!("Asking the model again about {n}."));
                app.ai_run(&ctx, step);
            }
        } else {
            app.status = Some(format!("Asking the model again about {n}."));
        }
        return;
    }
    if let Some((these, accept)) = act {
        // The next one not among them picked, so Enter after Enter goes down the list.
        let gone: std::collections::HashSet<i64> = these.iter().map(|s| s.gallery_id).collect();
        let last = ids.iter().rposition(|g| gone.contains(g)).unwrap_or(0);
        let next = ids[last..]
            .iter()
            .chain(ids[..last].iter().rev())
            .find(|g| !gone.contains(g))
            .copied();
        // A name typed over the model's is the one to search by.
        let mut these = these;
        if let Some((g, name)) = app
            .ai
            .edit_name
            .clone()
            .filter(|_| accept && task == llm::TASK_NOT_FOUND)
        {
            if let Some(s) = these.iter_mut().find(|s| s.gallery_id == g) {
                if !name.trim().is_empty() {
                    s.choice = Some((String::new(), name.trim().to_string()));
                }
                app.ai.edit_name = None;
            }
        }
        let n = these.len();
        let groups: Option<std::collections::HashSet<Vec<i64>>> = (task == llm::TASK_DUPES)
            .then(|| app.ai_dupe_groups())
            .flatten()
            .map(|g| g.into_iter().collect());
        let online = app.lookup.enabled;
        app.job(
            &ctx,
            format!(
                "{} {n} suggestions",
                if accept { "Accepting" } else { "Dismissing" }
            ),
            n,
            move |conn| {
                let acted = act_on(conn, task, &these, accept, groups.as_ref(), online);
                (these, acted)
            },
            move |app, ctx, (these, acted)| {
                if accept {
                    if task == llm::TASK_DUPES {
                        app.kept(ctx, &acted.kept);
                    } else {
                        for s in &these {
                            app.cards.remove(&s.gallery_id);
                            app.tags_changed(s.gallery_id);
                        }
                        app.lookup_changed();
                        app.lookup.decided_elsewhere();
                    }
                }
                if acted.start {
                    app.start_lookup(ctx);
                }
                let why = acted.why.unwrap_or_default();
                if n > 1 {
                    app.status = Some(format!(
                        "{} {} suggestions{}",
                        if accept { "Accepted" } else { "Dismissed" },
                        acted.ok,
                        if acted.failed > 0 {
                            format!("; {} left alone (the first: {why})", acted.failed)
                        } else {
                            String::new()
                        }
                    ));
                } else if acted.failed > 0 {
                    app.status = Some(format!("Not accepted: {why}"));
                } else if acted.kept.settled.first().is_some_and(|k| k.1.is_some()) {
                    app.status = Some(crate::dupes_ui::kept_text(&acted.kept, 1));
                }
                app.ai.picked.clear();
                // Unless another was gone to meanwhile.
                if app.ai.selected.is_none_or(|g| gone.contains(&g)) {
                    app.ai.selected = next;
                    app.ai.anchor = next;
                }
                app.ai.facts_read = None;
                app.ai.copies = None;
                app.ai_refresh();
            },
        );
    }
}

const DAY_MS: i64 = 86_400_000;
const PERIODS: [(&str, Option<i64>); 4] = [
    ("All time", None),
    ("Last 90 days", Some(90)),
    ("Last 30 days", Some(30)),
    ("Last 7 days", Some(7)),
];

fn share(n: usize, of: usize) -> String {
    if of > 0 {
        format!("{n}  ({:.1}%)", n as f64 * 100.0 / of as f64)
    } else {
        n.to_string()
    }
}

/// A step's suggestions counted: made, with and without a choice, and what became of them.
fn counts_grid(ui: &mut egui::Ui, id: &str, step: Step, list: &[Suggestion], elsewhere: &str) {
    let made = list.len();
    let chosen = list.iter().filter(|s| s.choice.is_some()).count();
    let (a, b) = step.kinds();
    let state = |st: &str| list.iter().filter(|s| s.state == st).count();
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([24.0, 4.0])
        .show(ui, |ui| {
            for (label, n) in [
                ("Made".to_string(), None),
                (format!("  {}", a.to_lowercase()), Some(chosen)),
                (format!("  {}", b.to_lowercase()), Some(made - chosen)),
                ("Waiting for you".to_string(), Some(state("new"))),
                ("Accepted".to_string(), Some(state("accepted"))),
                ("Dismissed".to_string(), Some(state("dismissed"))),
                (elsewhere.to_string(), Some(state(llm::GONE))),
            ] {
                ui.label(label);
                ui.label(n.map_or(made.to_string(), |n| share(n, made)));
                ui.end_row();
            }
        });
}

/// The Statistics page: each step's suggestions; for Review, the model against your own
/// decisions beside the lookup's own top pick; for Not found, what the new names found.
fn stats_page(app: &mut App, ui: &mut egui::Ui) {
    let period = app.ai.stats_period;
    let since = PERIODS[period]
        .1
        .map(|d| pandeh_core::now_ms() - d * DAY_MS);
    if app
        .ai
        .stats
        .as_ref()
        .is_none_or(|(p, at, _)| *p != period || at.elapsed() > Duration::from_secs(5))
    {
        app.ai.stats = Some((
            period,
            Instant::now(),
            llm::review_stats(&app.conn, since).unwrap_or_default(),
        ));
    }
    let s = app
        .ai
        .stats
        .as_ref()
        .map(|x| x.2.clone())
        .unwrap_or_default();
    let weak = ui.visuals().weak_text_color();
    let head = |ui: &mut egui::Ui, t: &str| {
        ui.add_space(10.0);
        ui.label(egui::RichText::new(t).strong().size(15.0));
    };
    let sub = |ui: &mut egui::Ui, t: &str| {
        ui.add_space(8.0);
        ui.label(egui::RichText::new(t).strong());
    };
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("ai-stats-period")
            .selected_text(PERIODS[period].0)
            .show_ui(ui, |ui| {
                for (i, (label, _)) in PERIODS.iter().enumerate() {
                    ui.selectable_value(&mut app.ai.stats_period, i, *label);
                }
            });
        ui.weak("Suggestions made in this time.");
    });

    head(ui, "1. Lookup review");
    egui::Grid::new("ai-stats-made").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
        let made = s.made as usize;
        for (label, n, tip) in [
            ("Made", s.made, "Galleries the model answered for"),
            ("  a result picked", s.picked, ""),
            ("  none of the results", s.none, ""),
            ("Waiting for you", s.waiting, ""),
            ("Accepted here", s.accepted, "Not counted below: the model's call, not yours"),
            ("Dismissed here", s.dismissed, ""),
        ] {
            ui.label(label).on_hover_text(tip);
            ui.label(if label == "Made" { n.to_string() } else { share(n as usize, made) });
            ui.end_row();
        }
        ui.label("Decided by you in Review").on_hover_text("After the model's suggestion, by the Review list's own buttons: what it's measured against below");
        ui.label(share(s.judged.len(), made));
        ui.end_row();
    });

    // Waiting: how the model's picks sit against the lookup's own order.
    let waiting: Vec<Facts> = app
        .ai
        .lists
        .get(TASK_REVIEW)
        .into_iter()
        .flatten()
        .filter(|x| x.state == "new" && x.choice.is_some())
        .filter_map(|x| app.ai.facts.get(&x.gallery_id).copied())
        .collect();
    if !waiting.is_empty() {
        let top = waiting.iter().filter(|f| f.rank == Some(0)).count();
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(format!(
                "Of those waiting with a result picked, the model went with the lookup's own top pick for {}, and another result for {}.",
                share(top, waiting.len()),
                share(waiting.iter().filter(|f| f.rank.is_some_and(|r| r > 0)).count(), waiting.len())
            ))
            .color(weak),
        );
    }

    sub(ui, "Against your own decisions");
    let n = s.judged.len();
    if n == 0 {
        ui.weak("Nothing to compare yet. Decide some of the galleries the model has answered for in the Lookup view's Review list (not by accepting the suggestion here): each one decided there is compared with what the model said, and with the lookup's own top pick.");
    } else {
        let both = s
            .judged
            .iter()
            .filter(|j| j.model_right && j.lookup_right)
            .count();
        let model_only = s
            .judged
            .iter()
            .filter(|j| j.model_right && !j.lookup_right)
            .count();
        let lookup_only = s
            .judged
            .iter()
            .filter(|j| !j.model_right && j.lookup_right)
            .count();
        let neither = n - both - model_only - lookup_only;
        let you_none: Vec<&llm::Judged> = s.judged.iter().filter(|j| j.you_none).collect();
        let you_pick: Vec<&llm::Judged> = s.judged.iter().filter(|j| !j.you_none).collect();
        ui.weak(format!("{n} galleries decided by you after the model answered. Right: what you chose (a result, or none of them)."));
        ui.add_space(4.0);
        egui::Grid::new("ai-stats-vs").num_columns(3).striped(true).spacing([24.0, 4.0]).show(ui, |ui| {
            ui.label("");
            ui.label(egui::RichText::new("The model").strong());
            ui.label(egui::RichText::new("The lookup's top pick").strong()).on_hover_text("The first result the lookup offered, as the Lookup statistics count it. It can't say none of them, so it's wrong wherever you did");
            ui.end_row();
            ui.label("Right");
            ui.label(share(s.judged.iter().filter(|j| j.model_right).count(), n));
            ui.label(share(s.judged.iter().filter(|j| j.lookup_right).count(), n));
            ui.end_row();
            ui.label("Where you picked a result");
            ui.label(share(you_pick.iter().filter(|j| j.model_right).count(), you_pick.len()));
            ui.label(share(you_pick.iter().filter(|j| j.lookup_right).count(), you_pick.len()));
            ui.end_row();
            ui.label("Where you said none of them");
            ui.label(share(you_none.iter().filter(|j| j.model_right).count(), you_none.len()));
            ui.label(egui::RichText::new("–").color(weak));
            ui.end_row();
            ui.label("Said none of them, wrongly").on_hover_text("The model said none of them where you picked a result");
            ui.label(share(you_pick.iter().filter(|j| j.model_none).count(), you_pick.len()));
            ui.label(egui::RichText::new("–").color(weak));
            ui.end_row();
        });
        ui.add_space(6.0);
        egui::Grid::new("ai-stats-split")
            .num_columns(2)
            .spacing([24.0, 4.0])
            .show(ui, |ui| {
                for (label, k) in [
                    ("Both right", both),
                    ("Only the model right", model_only),
                    ("Only the lookup right", lookup_only),
                    ("Both wrong", neither),
                ] {
                    ui.label(label);
                    ui.label(share(k, n));
                    ui.end_row();
                }
            });

        sub(ui, "By how sure the model was");
        ui.weak(
            "For choosing Accept all at: how often the model was right at each confidence or more.",
        );
        let mean = |right: bool| {
            let v: Vec<f64> = s
                .judged
                .iter()
                .filter(|j| j.model_right == right)
                .map(|j| j.confidence)
                .collect();
            (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
        };
        ui.weak(format!(
            "Average confidence when right {}, when wrong {}.",
            mean(true).map_or("–".into(), |m| format!("{:.0}%", m * 100.0)),
            mean(false).map_or("–".into(), |m| format!("{:.0}%", m * 100.0))
        ));
        ui.add_space(4.0);
        egui::Grid::new("ai-stats-conf")
            .num_columns(4)
            .striped(true)
            .spacing([24.0, 4.0])
            .show(ui, |ui| {
                for h in [
                    "At or above",
                    "Galleries",
                    "Model right",
                    "Lookup's top pick right",
                ] {
                    ui.label(egui::RichText::new(h).color(weak));
                }
                ui.end_row();
                for i in 0..10 {
                    let t = 0.5 + i as f64 * 0.05;
                    let at: Vec<&llm::Judged> = s
                        .judged
                        .iter()
                        .filter(|j| j.confidence >= t - 1e-9)
                        .collect();
                    let right = at.iter().filter(|j| j.model_right).count();
                    let tone = if !at.is_empty() && right as f64 / at.len() as f64 >= 0.95 {
                        crate::lookup_ui::GOOD
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.label(format!("{:.0}%", t * 100.0));
                    ui.label(at.len().to_string());
                    ui.label(egui::RichText::new(share(right, at.len())).color(tone));
                    ui.label(share(
                        at.iter().filter(|j| j.lookup_right).count(),
                        at.len(),
                    ));
                    ui.end_row();
                }
            });
        if s.models.len() > 1 {
            sub(ui, "By model");
            egui::Grid::new("ai-stats-models")
                .num_columns(4)
                .striped(true)
                .spacing([24.0, 4.0])
                .show(ui, |ui| {
                    for h in ["Model", "Suggestions", "Decided by you", "Agreed with you"] {
                        ui.label(egui::RichText::new(h).color(weak));
                    }
                    ui.end_row();
                    for (m, made, judged, agreed) in &s.models {
                        ui.label(m);
                        ui.label(made.to_string());
                        ui.label(judged.to_string());
                        ui.label(share(*agreed as usize, *judged as usize));
                        ui.end_row();
                    }
                });
        }
    }

    let in_period = |task: &str| -> Vec<Suggestion> {
        app.ai
            .lists
            .get(task)
            .into_iter()
            .flatten()
            .filter(|x| since.is_none_or(|t| x.at >= t))
            .cloned()
            .collect()
    };
    let lost = in_period(llm::TASK_NOT_FOUND);
    let dupes = in_period(llm::TASK_DUPES);

    head(ui, "2. Not found");
    counts_grid(
        ui,
        "ai-stats-lost",
        Step::NotFound,
        &lost,
        "Found or linked meanwhile",
    );
    if let Ok((pending, review, matched, none)) = llm::search_outcomes(&app.conn) {
        let total = (pending + review + matched + none) as usize;
        if total > 0 {
            sub(ui, "What the accepted names found (all time)");
            egui::Grid::new("ai-stats-found")
                .num_columns(2)
                .spacing([24.0, 4.0])
                .show(ui, |ui| {
                    for (label, k) in [
                        ("Matched", matched),
                        ("Waiting for review", review),
                        ("Still searching", pending),
                        ("Still not found", none),
                    ] {
                        ui.label(label);
                        ui.label(share(k as usize, total));
                        ui.end_row();
                    }
                });
            ui.weak("Those waiting for review go to step 1 next.");
        }
    }

    head(ui, "3. Duplicate galleries");
    counts_grid(
        ui,
        "ai-stats-dupes",
        Step::Dupes,
        &dupes,
        "Decided in the Dupe Checker meanwhile",
    );

    ui.add_space(10.0);
    ui.weak("Suggestions accepted here are left out of the comparison with your own decisions, and of the Lookup view's Statistics, which count only what you decided yourself.");
}
