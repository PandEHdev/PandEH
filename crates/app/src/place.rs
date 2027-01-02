//! Remember your place (Settings → General → When PandEH starts): the library as it was left
//! (its search, filters, sidebar choice, selected gallery and how far it was scrolled), and
//! with Everything the view that was open and the gallery being read, at its page.
//!
//! Written every few seconds while something changes, and when PandEH closes, so a crash or
//! a power cut loses little of it. A gallery is not opened again after a start that didn't
//! last long enough to write it anew: one that crashed PandEH would do so at every start.

use crate::App;
use eframe::egui;
use pandeh_core::db;
use pandeh_core::query::ListSpec;
use pandeh_core::rusqlite::Connection;
use pandeh_core::search::Status;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const MODE: &str = "remember_place";
const PLACE: &str = "place";
/// How often it is written while things change; also how long a start has to last before a
/// gallery opened again counts as opened safely.
const EVERY: Duration = Duration::from_secs(5);
/// How long the list is held at its place once drawn: the window and its panels take a few
/// frames to come to their size, which moves the rows.
const SETTLE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Remember {
    #[default]
    Nothing,
    Library,
    Everything,
}

impl Remember {
    const ALL: [Remember; 3] = [Remember::Nothing, Remember::Library, Remember::Everything];

    fn id(self) -> &'static str {
        match self {
            Remember::Nothing => "",
            Remember::Library => "library",
            Remember::Everything => "everything",
        }
    }

    fn from_id(s: &str) -> Remember {
        Remember::ALL
            .into_iter()
            .find(|r| r.id() == s)
            .unwrap_or_default()
    }

    fn label(self) -> &'static str {
        match self {
            Remember::Nothing => "No",
            Remember::Library => "Library position and filters only",
            Remember::Everything => "Everything: reopen as it last closed",
        }
    }
}

/// The gallery in the library's first row on screen, and how much of that row (0 to 1) is
/// scrolled past. None at the very top, which then stays the top when galleries are added.
pub type Top = Option<(i64, f32)>;

#[derive(Default)]
pub struct PlaceUi {
    remember: Remember,
    /// Where the library's list is, as last drawn.
    pub at: Top,
    /// Where it is to go back to, until it has been held there for a moment (since when).
    back_to: Option<((i64, f32), Option<Instant>)>,
    /// The reader opens in fullscreen, as it was.
    pub fullscreen: bool,
    /// As last written, and when that was looked at.
    written: String,
    looked: Option<Instant>,
}

/// What was written at the last run, if it is to be used.
pub fn saved(conn: &Connection) -> Option<Value> {
    let mode = Remember::from_id(&db::get_setting(conn, MODE)?);
    let place = db::get_setting(conn, PLACE).filter(|_| mode != Remember::Nothing)?;
    serde_json::from_str(&place).ok()
}

fn status_id(s: Status) -> &'static str {
    match s {
        Status::Unread => "unread",
        Status::Reading => "reading",
        Status::Finished => "finished",
    }
}

/// The search and filters, as kept.
fn filters(spec: &ListSpec) -> Value {
    json!({
        "query": spec.query,
        "favorites": spec.favorites_only,
        "status": spec.status.map(status_id),
        "min_rating": spec.min_rating,
        "updated": spec.updated,
        "collection": spec.collection,
        "root": spec.root,
        // The same shuffle, when sorted at random.
        "seed": spec.seed,
    })
}

/// Put them back into `spec`. A collection or library folder that is gone by now is left out.
pub fn put_back_filters(conn: &Connection, place: &Value, spec: &mut ListSpec) {
    let f = &place["filters"];
    let there = |table: &str, id: &Value| {
        let sql = format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)");
        id.as_i64()
            .filter(|id| conn.query_row(&sql, [id], |r| r.get(0)).unwrap_or(false))
    };
    spec.query = f["query"].as_str().unwrap_or_default().to_string();
    spec.favorites_only = f["favorites"].as_bool().unwrap_or(false);
    spec.status = [Status::Unread, Status::Reading, Status::Finished]
        .into_iter()
        .find(|s| f["status"] == status_id(*s));
    spec.min_rating = f["min_rating"].as_i64().unwrap_or(0);
    spec.updated = f["updated"].as_bool();
    spec.collection = there("collections", &f["collection"]);
    spec.root = there("roots", &f["root"]);
    if let Some(seed) = f["seed"].as_u64() {
        spec.seed = seed;
    }
}

impl App {
    fn place_now(&self) -> Value {
        // Not drawn since the start: still where it is to go back to.
        let top = self.place.back_to.map(|b| b.0).or(self.place.at);
        let mut v = json!({
            "filters": filters(&self.spec),
            "top": top.map(|(gid, into)| json!([gid, into])),
            "selected": self.selected.and_then(|i| self.ids.get(i)),
            // Closed while reading in this window: the library goes to that gallery, as it
            // does on the way back from the reader.
            "to_selected": self.reader.is_some() && !self.reader_window,
        });
        if self.place.remember == Remember::Everything {
            v["view"] = if self.lookup.open {
                json!(["lookup", self.lookup_shelf_name()])
            } else if self.downloads.open {
                json!(["downloads"])
            } else if self.doubles.open {
                json!(["dupes", self.doubles.tab as u8])
            } else if self.ai.open {
                json!(["ai", self.ai.step as u8])
            } else {
                Value::Null
            };
            v["reader"] = json!(self.reader.as_ref().map(|r| json!({
                "gallery": r.g.id,
                "page": r.page,
                "fullscreen": self.fullscreen || self.place.fullscreen,
                // Read to the end already: not once more because it was opened again.
                "counted": self.counted_read,
            })));
        }
        v
    }

    /// At the start, with the list read by the filters put back: the rest of the place.
    pub(crate) fn go_to_place(&mut self, place: Option<Value>) {
        let mode = db::get_setting(&self.conn, MODE).unwrap_or_default();
        self.place.remember = Remember::from_id(&mode);
        self.place.looked = Some(Instant::now());
        let Some(place) = place else { return };
        self.selected = place["selected"]
            .as_i64()
            .and_then(|gid| self.ids.iter().position(|id| *id == gid));
        self.anchor = self.selected;
        // The startup scan may add galleries above it: it stays in sight then (hold_place).
        self.listed_for = Some((self.spec.clone(), self.title_parts));
        let top = &place["top"];
        self.place.back_to = top[0]
            .as_i64()
            .zip(top[1].as_f64())
            .map(|(gid, into)| ((gid, into.clamp(0.0, 1.0) as f32), None));
        if place["to_selected"] == true && self.selected.is_some() {
            self.reveal = self.selected;
            self.reveal_center = true;
            self.place.back_to = None;
        }
        if self.place.remember != Remember::Everything {
            return;
        }
        let view = &place["view"];
        let nth = view[1].as_u64().unwrap_or(0);
        match view[0].as_str() {
            Some("lookup") => {
                self.lookup.open = true;
                self.show_lookup_shelf(view[1].as_str().unwrap_or_default());
            }
            Some("downloads") => self.downloads.open = true,
            Some("dupes") => {
                use crate::dupes_ui::DupeTab as T;
                let tab = [T::Galleries, T::Pages, T::Versions, T::Groups]
                    .into_iter()
                    .find(|t| *t as u64 == nth);
                self.open_dupe_checker(tab.unwrap_or_default());
            }
            Some("ai") if self.ai.enabled => {
                use crate::ai_ui::Step as S;
                self.ai.open = true;
                let step = [S::Review, S::NotFound, S::Dupes]
                    .into_iter()
                    .find(|s| *s as u64 == nth);
                self.ai.step = step.unwrap_or_default();
            }
            _ => {}
        }
        let reader = &place["reader"];
        let Some(gid) = reader["gallery"].as_i64() else {
            return;
        };
        // Written again once this start has lasted a while.
        let mut without = place.clone();
        without["reader"] = Value::Null;
        self.place.written = without.to_string();
        let _ = db::set_setting(&self.conn, PLACE, &self.place.written);
        // Deleted, or gone from disk, since.
        if self.card(gid).is_none_or(|c| c.g.missing) {
            return;
        }
        self.counted_for = Some(gid);
        self.counted_read = reader["counted"].as_bool().unwrap_or(false);
        if !self.read_gallery(gid) {
            return;
        }
        self.go_to_page(reader["page"].as_u64().unwrap_or(0) as usize);
        self.place.fullscreen = reader["fullscreen"].as_bool().unwrap_or(false);
        if self.reader_window && self.place.back_to.is_some() {
            // The library is seen beside it: where it was, rather than at that gallery.
            self.reveal = None;
            self.reveal_center = false;
        } else {
            // Coming back from the reader goes to its gallery, as always.
            self.place.back_to = None;
        }
    }

    /// Write it down if it changed. Without `ctx` PandEH is closing: at once then, and not
    /// through the worker, which may not run again.
    pub(crate) fn keep_place(&mut self, ctx: Option<&egui::Context>) {
        let closing = ctx.is_none();
        if self.place.remember == Remember::Nothing || self.bench.is_some() || self.rbench.is_some()
        {
            return;
        }
        let since = self.place.looked.map_or(EVERY, |t| t.elapsed());
        if let Some(ctx) = ctx.filter(|_| since < EVERY) {
            // Nothing may happen by then to have this looked at again.
            ctx.request_repaint_after(EVERY - since);
            return;
        }
        self.place.looked = Some(Instant::now());
        let now = self.place_now().to_string();
        if now == self.place.written {
            return;
        }
        if closing {
            let _ = db::set_setting(&self.conn, PLACE, &now);
        } else {
            self.save_setting(PLACE, now.clone());
        }
        self.place.written = now;
    }

    /// The library's list about to be drawn is scrolled to where it was. `row` gives a
    /// gallery's top and bottom in it, by its place in the list.
    pub(crate) fn scroll_to_place(
        &mut self,
        ctx: &egui::Context,
        row: impl Fn(usize) -> Option<(f32, f32)>,
    ) {
        let Some(((gid, into), since)) = self.place.back_to else {
            return;
        };
        // Scrolled, or a key or button pressed, since it was first there: that counts.
        let moved = since.is_some()
            && ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::MouseWheel { .. }
                            | egui::Event::Key { pressed: true, .. }
                            | egui::Event::PointerButton { pressed: true, .. }
                    )
                })
            });
        let since = since.unwrap_or_else(Instant::now);
        let to = (self.ids.iter().position(|id| *id == gid)).and_then(row);
        let elsewhere = self.reveal.is_some() || self.scroll_to.is_some();
        let (Some((top, bottom)), false) = (to, moved || elsewhere) else {
            self.place.back_to = None;
            return;
        };
        self.scroll_to = Some(top + into * (bottom - top));
        if since.elapsed() < SETTLE {
            self.place.back_to = Some(((gid, into), Some(since)));
            ctx.request_repaint();
        } else {
            self.place.back_to = None;
        }
    }
}

/// Settings → General → When PandEH starts.
pub fn setting(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label("Remember your place:");
        let mut now = app.place.remember;
        egui::ComboBox::from_id_salt("remember-place")
            .selected_text(now.label())
            .show_ui(ui, |ui| {
                for r in Remember::ALL {
                    ui.selectable_value(&mut now, r, r.label());
                }
            })
            .response
            .on_hover_text("What PandEH goes back to when it starts. The library: its search, filters, collection or folder, the selected gallery and how far it was scrolled. Everything: also the view that was open, and the gallery you were reading, at its page. A launch password is asked for first.");
        if now != app.place.remember {
            app.place.remember = now;
            app.place.written.clear();
            app.place.looked = None;
            app.save_setting(MODE, now.id().to_string());
            if now == Remember::Nothing {
                // Nothing of the last search or gallery stays behind.
                app.save_setting(PLACE, String::new());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_come_back_as_they_were_without_what_is_gone() {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO collections(id, name, created_at) VALUES (7, 'Reading', 0)",
        )
        .unwrap();
        let spec = ListSpec {
            query: "artist:\"some one\" pages:>20".into(),
            favorites_only: true,
            status: Some(Status::Reading),
            min_rating: 4,
            updated: Some(false),
            collection: Some(7),
            seed: u64::MAX - 3,
            ..ListSpec::default()
        };
        // Through text, as it is kept.
        let kept = json!({ "filters": filters(&spec) }).to_string();
        let place: Value = serde_json::from_str(&kept).unwrap();
        let mut back = ListSpec::default();
        put_back_filters(&conn, &place, &mut back);
        assert_eq!(filters(&back), filters(&spec));

        conn.execute("DELETE FROM collections", []).unwrap();
        put_back_filters(&conn, &place, &mut back);
        assert_eq!(back.collection, None, "the collection was deleted since");
        assert!(back.favorites_only);

        // Something else there (a hand-edited or newer database): no filters, no crash.
        put_back_filters(&conn, &json!([1, "x"]), &mut back);
        assert_eq!(back.query, "");
        assert_eq!(back.status, None);
    }

    #[test]
    fn it_is_only_used_while_switched_on() {
        let conn = db::open_in_memory().unwrap();
        db::set_setting(&conn, PLACE, "{\"selected\":3}").unwrap();
        assert!(saved(&conn).is_none());
        for r in Remember::ALL {
            assert_eq!(Remember::from_id(r.id()), r);
            db::set_setting(&conn, MODE, r.id()).unwrap();
            assert_eq!(saved(&conn).is_some(), r != Remember::Nothing);
        }
        db::set_setting(&conn, PLACE, "not json").unwrap();
        assert!(saved(&conn).is_none());
    }
}
