//! A problem report to paste into a message: what is needed to work out what went wrong,
//! without sign-ins, keys or the Windows user folder. And the notice after a crash.

use crate::App;
use eframe::egui;

/// Log lines in a report.
const LOG_LINES: usize = 300;

/// Settings never put in a report: secrets, by their names.
fn secret(key: &str) -> bool {
    [
        "key", "password", "hash", "token", "secret", "cookie", "session", "lock",
    ]
    .iter()
    .any(|s| key.contains(s))
}

/// The Windows user folder (C:\Users\<name>) replaced by %USERPROFILE%, in either slash
/// and any case, so the report does not carry the user's name.
fn hide_user(text: &str) -> String {
    let Some(profile) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|p| p.to_string_lossy().into_owned())
    else {
        return text.to_string();
    };
    let profile = profile.trim_end_matches(['\\', '/']);
    if profile.len() < 4 {
        return text.to_string();
    }
    let mut out = text.to_string();
    for form in [
        profile.to_string(),
        profile.replace('\\', "/"),
        profile.replace('\\', "\\\\"),
    ] {
        out = replace_ignoring_case(&out, &form, "%USERPROFILE%");
    }
    out
}

fn replace_ignoring_case(text: &str, find: &str, with: &str) -> String {
    // ASCII case only, so byte positions match between the text and its lowercase copy.
    let (lower, needle) = (text.to_ascii_lowercase(), find.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find(&needle) {
        out.push_str(&text[at..at + i]);
        out.push_str(with);
        at += i + needle.len();
    }
    out.push_str(&text[at..]);
    out
}

impl App {
    /// The report's text.
    pub fn problem_report(&self) -> String {
        let anon = self.anonymizer();
        let words = |t: &str| match &anon {
            Some(a) => a.text(t),
            None => t.to_string(),
        };
        let mut r = String::new();
        let mut line = |s: String| {
            r.push_str(&s);
            r.push('\n');
        };
        line(format!(
            "PandEH problem report — version {}, {} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
        line(format!(
            "Made {}",
            pandeh_core::log::stamp(pandeh_core::now_ms())
        ));
        if anon.is_some() {
            line("Gallery data is anonymized: [gallery #12] is one of the library's, by its number in PandEH (id:12 in the search box finds it); [text 3] and the like are the same thing wherever they come again".into());
        } else {
            line(format!(
                "Data folder: {}",
                pandeh_core::paths::data_dir().display()
            ));
        }
        if let Some(c) = pandeh_core::log::previous_crash() {
            line(format!(
                "The last session crashed: {}",
                anon.as_ref().map_or(c.clone(), |a| a.crash(&c))
            ));
        }

        line(String::new());
        line("== Library".into());
        let galleries: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM galleries WHERE missing=0", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        let inbox = self
            .roots
            .values()
            .filter(|r| r.role == pandeh_core::db::RootRole::Inbox)
            .count();
        line(format!(
            "{galleries} galleries; {} folders ({inbox} inbox); {} offline now",
            self.roots.len(),
            self.offline.len()
        ));

        line(String::new());
        line("== Online lookup".into());
        for e in &self.lookup.sites {
            let Ok(s) = pandeh_lookup::status(&self.conn, e.provider) else {
                continue;
            };
            let mut l = format!(
                "{}: {} waiting, {} found, {} to review, {} matched, {} not found, {} failed; {} requests today",
                e.provider.name(),
                s.pending,
                s.identified,
                s.review,
                s.done,
                s.none,
                s.failed,
                s.used_today
            );
            if s.slow_until > pandeh_core::now_ms() {
                l.push_str(&format!(
                    "; half speed until {}",
                    pandeh_core::log::stamp(s.slow_until)
                ));
            }
            if let Some(h) = &s.halted {
                l.push_str(&format!("; stopped: {}", words(h)));
            }
            line(l);
        }

        line(String::new());
        line("== Downloads".into());
        let states: Vec<String> = self
            .conn
            .prepare("SELECT state, COUNT(*) FROM downloads GROUP BY state ORDER BY state")
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok(format!(
                        "{} {}",
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(0)?
                    ))
                })?
                .collect()
            })
            .unwrap_or_default();
        line(if states.is_empty() {
            "none".into()
        } else {
            states.join(", ")
        });

        line(String::new());
        line("== Settings (sign-ins and keys left out)".into());
        let settings: Vec<(String, String)> = self
            .conn
            .prepare("SELECT key, value FROM settings ORDER BY key")
            .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .unwrap_or_default();
        for (k, v) in settings {
            // Which galleries newer versions were asked for is no part of a problem.
            if secret(&k)
                || k.starts_with("newer_for:")
                || k.starts_with("newer_auto:")
                || k == "newer_gp"
                || k == "newer_archives"
                || k == pandeh_core::dupes::COMPARED
            {
                continue;
            }
            if anon.is_some() {
                line(crate::scrub::setting(&k, &v));
                continue;
            }
            let v: String = if v.chars().count() > 200 {
                format!(
                    "{}… ({} characters)",
                    v.chars().take(200).collect::<String>(),
                    v.chars().count()
                )
            } else {
                v
            };
            line(format!("{k} = {}", v.replace('\n', " ")));
        }

        line(String::new());
        line(format!("== The log's last {LOG_LINES} lines"));
        let tail = pandeh_core::log::tail(LOG_LINES);
        line(anon.as_ref().map_or(tail.clone(), |a| a.log(&tail)));

        // Last, once every label has been given.
        if let Some(legend) = anon.map(|a| a.legend(&self.conn)).filter(|l| !l.is_empty()) {
            line(String::new());
            line("== What the names are like (those not listed are short and plain)".into());
            legend.into_iter().for_each(&mut line);
        }
        hide_user(&r)
    }

    /// For text others will see, unless the user turned that off.
    pub fn anonymizer(&self) -> Option<crate::scrub::Anonymizer> {
        self.scrub_reports
            .then(|| crate::scrub::Anonymizer::new(&self.conn))
    }

    /// Copies the report and says so.
    pub fn copy_problem_report(&mut self, ctx: &egui::Context) {
        ctx.copy_text(self.problem_report());
        self.status = Some(
            if self.scrub_reports {
                "Problem report copied, gallery data anonymized: paste it into a message."
            } else {
                "Problem report copied, gallery names in the log included: paste it into a message."
            }
            .into(),
        );
    }
}

/// The hover text of the button that copies a report.
pub const REPORT_HOVER: &str = "Copies PandEH's version, settings, lookup and download state and the log's last lines, for a message about a problem. Sign-ins, keys and your Windows user folder are always left out, and gallery data is anonymized with the option beside it.";

/// Beside the buttons that copy: whether gallery data is anonymized.
pub fn scrub_option(app: &mut App, ui: &mut egui::Ui) {
    if ui
        .checkbox(&mut app.scrub_reports, "Anonymize gallery data")
        .on_hover_text("Titles, artists, tags, searches, links, folders and file names are replaced with labels. A gallery of yours goes by its number here, which says nothing to anyone else: search id:12 to see which one [gallery #12] is. For reports others will see")
        .changed()
    {
        app.save_setting("report_scrub", (app.scrub_reports as u8).to_string());
    }
}

/// After a crash (the last session logged one): says so, with the report a click away.
pub fn crash_window(app: &mut App, ctx: &egui::Context) {
    let Some(crash) = pandeh_core::log::previous_crash() else {
        return;
    };
    let mut close = false;
    egui::Window::new("PandEH crashed last time")
        .collapsible(false)
        .resizable(false)
        .default_width(460.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label("Part of PandEH stopped with an error the last time it ran:");
            let short: String = crash.chars().take(240).collect();
            ui.add(egui::Label::new(egui::RichText::new(hide_user(&short)).weak()).wrap());
            ui.add_space(4.0);
            ui.label("A problem report has the details needed to work out why.");
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("Copy a problem report")
                    .on_hover_text(REPORT_HOVER)
                    .clicked()
                {
                    app.copy_problem_report(ctx);
                }
                scrub_option(app, ui);
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
    if close {
        pandeh_core::log::clear_previous_crash();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_folder_and_secrets_are_left_out() {
        assert_eq!(
            replace_ignoring_case(
                r"at C:\Users\Someone\.cargo and c:\users\someone\x",
                r"C:\Users\Someone",
                "%USERPROFILE%"
            ),
            r"at %USERPROFILE%\.cargo and %USERPROFILE%\x"
        );
        assert!(
            secret("companion_key")
                && secret("launch_password")
                && !secret("lookup_search_ms")
                && !secret("download_dir")
        );
    }
}
