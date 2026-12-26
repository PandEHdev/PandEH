//! The temporary playlist: galleries put aside to read in order, top to bottom, like a
//! music playlist. Kept in memory only, so it is empty again at the next start. Shown at
//! the top of the sidebar, where it can be reordered by dragging; while a gallery opened
//! from it is read, next and previous gallery go along the playlist.

use crate::App;
use eframe::egui;

#[derive(Default)]
pub struct Playlist {
    pub ids: Vec<i64>,
    /// Reading from the playlist: where the open gallery is in it.
    pub playing: Option<usize>,
}

impl Playlist {
    pub fn contains(&self, gid: i64) -> bool {
        self.ids.contains(&gid)
    }
}

impl App {
    /// Add the gallery to the end of the playlist, or take it off.
    pub fn playlist_toggle(&mut self, gid: i64) {
        if let Some(pos) = self.playlist.ids.iter().position(|g| *g == gid) {
            self.playlist.ids.remove(pos);
            self.playlist.playing = match self.playlist.playing {
                Some(p) if p == pos => None,
                Some(p) if p > pos => Some(p - 1),
                other => other,
            };
            self.status = Some("Taken off the playlist".into());
        } else {
            self.playlist.ids.push(gid);
            self.status = Some(format!(
                "On the playlist ({} in it)",
                self.playlist.ids.len()
            ));
        }
    }

    /// Read the playlist's gallery at `pos`, where it was left off; next and previous
    /// gallery then go along the playlist.
    pub fn playlist_play(&mut self, pos: usize) -> bool {
        let Some(&gid) = self.playlist.ids.get(pos) else {
            return false;
        };
        let idx = match self.ids.iter().position(|g| *g == gid) {
            Some(i) => i,
            None => {
                // Not in the list shown now (a search): put at its end until it is refreshed.
                self.ids.push(gid);
                self.ids.len() - 1
            }
        };
        let opened = self.open_gallery_at(idx, crate::reader::Start::Resume);
        if opened {
            self.playlist.playing = Some(pos);
        }
        opened
    }

    /// Reading from the playlist: on to the next one (or back). False at either end, or
    /// when not reading from it.
    pub fn playlist_step(&mut self, forward: bool) -> bool {
        let Some(pos) = self.playlist.playing else {
            return false;
        };
        let next = if forward {
            pos + 1
        } else {
            pos.wrapping_sub(1)
        };
        if next >= self.playlist.ids.len() {
            self.status = Some(if forward {
                "The end of the playlist".into()
            } else {
                "The start of the playlist".into()
            });
            return true;
        }
        self.playlist_play(next)
    }
}

/// The playlist at the top of the sidebar: drag to reorder, click to read, ✖ to take off.
pub fn section(app: &mut App, ui: &mut egui::Ui) {
    if app.playlist.ids.is_empty() {
        return;
    }
    let mut play: Option<usize> = None;
    let mut remove: Option<usize> = None;
    let mut moved: Option<(usize, usize)> = None;
    let mut clear = false;
    ui.horizontal(|ui| {
        ui.strong(format!("Playlist ({})", app.playlist.ids.len()));
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                clear = ui.small_button("Clear").clicked();
                if ui
                    .small_button("▶")
                    .on_hover_text("Read from the top")
                    .clicked()
                {
                    play = Some(0);
                }
            },
        );
    });
    let ids = app.playlist.ids.clone();
    let playing = app.playlist.playing;
    egui::ScrollArea::vertical()
        .id_salt("playlist")
        .max_height(220.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, gid) in ids.iter().enumerate() {
                let title = app
                    .card(*gid)
                    .map(|c| app.shown_title(&c.g))
                    .unwrap_or_else(|| format!("#{gid}"));
                let row = ui.horizontal(|ui| {
                    // The handle drags the row; drop it on another to move it there.
                    ui.dnd_drag_source(egui::Id::unique(("playlist-item", i)), i, |ui| {
                        ui.label(egui::RichText::new("≡").weak());
                    })
                    .response
                    .on_hover_text("Drag to move");
                    let text = if playing == Some(i) {
                        egui::RichText::new(format!("▶ {title}")).strong()
                    } else {
                        egui::RichText::new(&title)
                    };
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if ui
                                .small_button("✖")
                                .on_hover_text("Take off the playlist")
                                .clicked()
                            {
                                remove = Some(i);
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Label::new(text)
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text(&title)
                                        .clicked()
                                    {
                                        play = Some(i);
                                    }
                                },
                            );
                        },
                    );
                });
                // A row dragged onto this one goes here.
                let resp = row.response;
                if let Some(from) = resp.dnd_release_payload::<usize>() {
                    moved = Some((*from, i));
                } else if resp.dnd_hover_payload::<usize>().is_some() {
                    ui.painter().hline(
                        resp.rect.x_range(),
                        resp.rect.top(),
                        egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
                    );
                }
            }
        });
    ui.separator();
    if let Some((from, to)) = moved.filter(|(f, t)| f != t) {
        let gid = app.playlist.ids.remove(from);
        app.playlist.ids.insert(to, gid);
        // The one being read keeps its place in the order.
        if let Some(p) = app.playlist.playing {
            app.playlist.playing = app.playlist.ids.iter().position(|g| *g == ids[p]);
        }
    }
    if let Some(i) = remove {
        let gid = app.playlist.ids[i];
        app.playlist_toggle(gid);
    }
    if clear {
        app.playlist.ids.clear();
        app.playlist.playing = None;
    }
    if let Some(i) = play {
        app.playlist_play(i);
    }
}

/// A small list icon (three lines), `size` across: lit when the gallery is on the playlist.
pub fn paint_icon(painter: &egui::Painter, center: egui::Pos2, size: f32, color: egui::Color32) {
    let w = size * 0.8;
    let stroke = egui::Stroke::new((size * 0.12).max(1.5), color);
    for k in [-1.0, 0.0, 1.0] {
        let y = center.y + k * size * 0.28;
        painter.line_segment(
            [
                egui::pos2(center.x - w / 2.0 + size * 0.18, y),
                egui::pos2(center.x + w / 2.0, y),
            ],
            stroke,
        );
        painter.circle_filled(egui::pos2(center.x - w / 2.0, y), stroke.width * 0.7, color);
    }
}

/// The playlist toggle as an icon button, `size` across.
pub fn icon_button(ui: &mut egui::Ui, on: bool, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let color = match (on, resp.hovered()) {
        (true, _) => ui.visuals().selection.stroke.color,
        (false, true) => egui::Color32::from_gray(170),
        (false, false) => egui::Color32::from_gray(95),
    };
    paint_icon(ui.painter(), rect.center(), size * 0.8, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
