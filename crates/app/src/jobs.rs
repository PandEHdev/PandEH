//! Changes to many galleries at once, off the UI thread.
//!
//! The window's own connection writes only for a handful of galleries. Anything that can be
//! the whole library is a job: a thread of its own (the database worker stays free for the
//! library list), writing in short steps (`db::in_steps`) so that a click that writes gets
//! in between them, and then the rest of the work on the UI thread with what came of it.

use crate::{store, App, Event};
use eframe::egui;
use pandeh_core::rusqlite::Connection;
use std::sync::{Arc, Mutex};

/// Up to this many galleries are changed at once, before the frame ends: a few milliseconds,
/// and the lists are right in the same frame.
const AT_ONCE: usize = 20;

/// For a job that can be any size.
pub(crate) const MANY: usize = usize::MAX;

/// What the job running now does, if one is.
#[derive(Clone, Default)]
pub(crate) struct Running(Arc<Mutex<Option<String>>>);

impl Running {
    pub(crate) fn what(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, what: Option<String>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = what;
    }
}

/// Lets the next job start when this one ends, a panic included.
struct Ends(Running);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

impl App {
    /// Say something where the user is looking: in the Tools window, or the status bar
    /// (which that window covers).
    pub(crate) fn say(&mut self, in_tools: bool, text: String) {
        if in_tools {
            self.tools.message = Some(text);
        } else {
            self.status = Some(text);
        }
    }

    /// Change `size` galleries: `work` with a database connection, then `done` with its
    /// result. One long job at a time: another is refused, and says so, as it would work
    /// from lists the first is still changing.
    pub(crate) fn job<R: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        what: impl Into<String>,
        size: usize,
        work: impl FnOnce(&mut Connection) -> R + Send + 'static,
        done: impl FnOnce(&mut App, &egui::Context, R) + Send + 'static,
    ) {
        if size <= AT_ONCE {
            let result = work(&mut self.conn);
            return done(self, ctx, result);
        }
        let in_tools = self.tools.open;
        let what = what.into();
        if let Some(other) = self.long_job.what() {
            return self.say(
                in_tools,
                format!("Not done: \"{other}\" is still going on. Try again once it is finished."),
            );
        }
        self.long_job.set(Some(what.clone()));
        let ends = Ends(self.long_job.clone());
        let text = format!("{what}…");
        self.say(in_tools, text.clone());
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        let started = store::own_thread(&self.db_path, "job", move |conn| {
            let ends = ends;
            let running = pandeh_core::log::begin("app", what);
            let result = work(conn);
            drop(running);
            drop(ends);
            let _ = tx.send(Event::JobDone(Box::new(move |app, ctx| {
                for said in [&mut app.status, &mut app.tools.message] {
                    if said.as_deref() == Some(&text) {
                        *said = None;
                    }
                }
                done(app, ctx, result);
            })));
            ctx.request_repaint();
        });
        if let Err(e) = started {
            self.say(in_tools, format!("Could not start: {e:#}"));
        }
    }
}
