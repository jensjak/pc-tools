//! Batch-Umbenenner – viele Dateien auf einmal umbenennen, mit Live-Vorschau und Rückgängig.
#![windows_subsystem = "windows"]

mod engine;

use eframe::egui::{
    self, pos2, text::LayoutJob, text::TextWrapping, vec2, Align, Align2, Color32, FontData, FontDefinitions,
    FontFamily, FontId, Frame, Galley, Layout, Margin, Rect, Response, RichText, Sense, Stroke, Ui,
};
use engine::{Case, DateSource, ExtMode, Item, PreviewResult, Settings, SortBy, Status};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(0x3d, 0xd6, 0xf5);
const ORANGE: Color32 = Color32::from_rgb(0xff, 0xa9, 0x4d);
const DANGER: Color32 = Color32::from_rgb(0xe0, 0x3e, 0x5c);
const TEXT: Color32 = Color32::from_gray(232);
const MUTED: Color32 = Color32::from_gray(140);
const FAINT: Color32 = Color32::from_gray(75);
const LINE: Color32 = Color32::from_gray(26);
const ROW_H: f32 = 28.0;

// ============================================================================ UI-Helfer
fn sb(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("sb".into()))
}
fn reg(size: f32) -> FontId {
    FontId::proportional(size)
}
fn elided(ctx: &egui::Context, text: &str, font: FontId, color: Color32, max_w: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping { max_width: max_w.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ctx.fonts(|f| f.layout_job(job))
}
fn cell_text(ui: &Ui, r: Rect, text: &str, font: FontId, color: Color32, right: bool) {
    let g = elided(ui.ctx(), text, font, color, r.width());
    let y = r.center().y - g.size().y / 2.0;
    let x = if right { r.right() - g.size().x } else { r.left() };
    ui.painter().with_clip_rect(r.expand(1.0)).galley(pos2(x, y), g, color);
}
fn split_cols(r: Rect, spec: &[f32]) -> Vec<Rect> {
    let gap = 12.0;
    let fixed: f32 = spec.iter().filter(|w| **w > 0.0).sum();
    let weights: f32 = spec.iter().filter(|w| **w < 0.0).map(|w| -w).sum();
    let flex = (r.width() - fixed - gap * (spec.len() as f32 - 1.0)).max(20.0);
    let mut x = r.left();
    spec.iter()
        .map(|&w| {
            let width = if w > 0.0 { w } else { flex * (-w) / weights.max(1e-6) };
            let cell = Rect::from_min_max(pos2(x, r.top()), pos2(x + width, r.bottom()));
            x += width + gap;
            cell
        })
        .collect()
}
fn row_bg(ui: &Ui, rect: Rect, resp: &Response) {
    if resp.hovered() {
        ui.painter().rect_filled(rect.shrink2(vec2(2.0, 1.0)), 6.0, Color32::from_gray(16));
    }
}
fn primary_button(ui: &mut Ui, text: &str, enabled: bool) -> bool {
    let b = egui::Button::new(RichText::new(text).font(sb(14.0)).color(if enabled { Color32::BLACK } else { MUTED }))
        .fill(if enabled { ACCENT } else { Color32::from_gray(22) })
        .rounding(8.0)
        .min_size(vec2(0.0, 34.0));
    ui.add_enabled(enabled, b).clicked()
}
fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    Frame::none()
        .fill(Color32::from_gray(8))
        .stroke(Stroke::new(1.0_f32, Color32::from_gray(26)))
        .rounding(10.0)
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(sb(11.5)).color(MUTED));
            ui.add_space(4.0);
            add(ui);
        });
    ui.add_space(10.0);
}
fn text_field(ui: &mut Ui, s: &mut String, hint: &str) -> Response {
    ui.add(egui::TextEdit::singleline(s).hint_text(hint).desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)))
}
fn combo<T: PartialEq + Copy>(ui: &mut Ui, id: &str, value: &mut T, options: &[(T, &str)]) {
    let current = options.iter().find(|(v, _)| v == value).map(|(_, l)| *l).unwrap_or("");
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(current).show_ui(ui, |ui| {
        for (v, l) in options {
            ui.selectable_value(value, *v, *l);
        }
    });
}
fn chip(ui: &mut Ui, text: &str, tip: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(text).font(sb(12.5)).color(ACCENT))
            .fill(Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 20))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 60)))
            .rounding(20.0),
    )
    .on_hover_text(tip)
    .clicked()
}

// ============================================================================ App
struct App {
    items: Vec<Item>,
    s: Settings,
    preview: PreviewResult,
    computed_for: Option<(Settings, u64)>,
    items_gen: u64,
    recursive: bool,
    undo: Vec<(PathBuf, PathBuf)>,
    message: Option<(String, bool, Instant)>,
    confirm: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext, start: Vec<PathBuf>) -> Self {
        setup_style(&cc.egui_ctx);
        let mut app = App {
            items: Vec::new(),
            s: Settings::default(),
            preview: PreviewResult { rows: Vec::new(), settings_error: None },
            computed_for: None,
            items_gen: 0,
            recursive: false,
            undo: Vec::new(),
            message: None,
            confirm: false,
        };
        app.add_paths(start);
        app
    }

    fn flash(&mut self, s: impl Into<String>, error: bool) {
        self.message = Some((s.into(), error, Instant::now()));
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        let mut known: HashSet<PathBuf> = self.items.iter().map(|i| i.path.clone()).collect();
        let mut files = Vec::new();
        for p in paths {
            if p.is_dir() {
                collect_files(&p, self.recursive, &mut files);
            } else {
                files.push(p);
            }
        }
        let before = self.items.len();
        for f in files {
            if known.insert(f.clone()) {
                if let Some(it) = Item::load(f) {
                    self.items.push(it);
                }
            }
        }
        let added = self.items.len() - before;
        if added > 0 {
            self.items_gen += 1;
            self.flash(format!("{added} Dateien hinzugefügt"), false);
        }
    }

    fn recompute(&mut self) {
        let key = (self.s.clone(), self.items_gen);
        if self.computed_for.as_ref() != Some(&key) {
            self.preview = engine::compute(&self.items, &self.s);
            self.computed_for = Some(key);
        }
    }

    fn stats(&self) -> (usize, usize) {
        let changes = self.preview.rows.iter().filter(|r| r.status == Status::Ok).count();
        let errors = self.preview.rows.iter().filter(|r| matches!(r.status, Status::Error(_))).count();
        (changes, errors)
    }

    fn run_rename(&mut self) {
        let ops: Vec<(PathBuf, PathBuf)> = self
            .preview
            .rows
            .iter()
            .filter(|r| r.status == Status::Ok)
            .map(|r| {
                let old = self.items[r.item].path.clone();
                let new = old.with_file_name(&r.new_name);
                (old, new)
            })
            .collect();
        let (done, failed) = engine::apply(&ops);
        self.after_apply(&done, &failed, "umbenannt");
        self.undo = done;
    }

    fn run_undo(&mut self) {
        let ops: Vec<(PathBuf, PathBuf)> = self.undo.iter().map(|(o, n)| (n.clone(), o.clone())).collect();
        let (done, failed) = engine::apply(&ops);
        self.after_apply(&done, &failed, "zurückbenannt");
        self.undo.clear();
    }

    fn after_apply(&mut self, done: &[(PathBuf, PathBuf)], failed: &[(PathBuf, String)], verb: &str) {
        for (old, new) in done {
            if let Some(it) = self.items.iter_mut().find(|i| &i.path == old) {
                it.path = new.clone();
            }
        }
        self.items_gen += 1;
        if failed.is_empty() {
            self.flash(format!("{} Dateien {verb}.", done.len()), false);
        } else {
            let first = &failed[0];
            self.flash(
                format!("{} {verb}, {} fehlgeschlagen – z. B. {}: {}", done.len(), failed.len(), first.0.display(), first.1),
                true,
            );
        }
    }

    // ------------------------------------------------------------------ Panels
    fn top_bar(&mut self, ctx: &egui::Context) {
        let mut add: Vec<PathBuf> = Vec::new();
        let mut clear = false;
        let mut undo = false;
        egui::TopBottomPanel::top("top")
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 14.0, right: 14.0, top: 10.0, bottom: 10.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    let p = ui.painter();
                    for (k, c) in [ACCENT, ORANGE, ACCENT].iter().enumerate() {
                        let y = r.top() + k as f32 * 6.5;
                        p.rect_filled(Rect::from_min_size(pos2(r.left(), y), vec2(7.0, 5.0)), 1.5, Color32::from_gray(90));
                        p.rect_filled(Rect::from_min_size(pos2(r.left() + 10.0, y), vec2(8.0, 5.0)), 1.5, *c);
                    }
                    ui.label(RichText::new("Batch-Umbenenner").font(sb(16.0)).color(TEXT));
                    ui.add_space(18.0);
                    if ui.button("Dateien hinzufügen …").clicked() {
                        if let Some(files) = rfd::FileDialog::new().set_title("Dateien wählen").pick_files() {
                            add.extend(files);
                        }
                    }
                    if ui.button("Ordner hinzufügen …").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().set_title("Ordner wählen").pick_folder() {
                            add.push(dir);
                        }
                    }
                    ui.checkbox(&mut self.recursive, "inkl. Unterordner");
                    ui.add_space(8.0);
                    if ui.add_enabled(!self.items.is_empty(), egui::Button::new("Liste leeren")).clicked() {
                        clear = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.undo.is_empty() { "↶ Rückgängig".to_string() } else { format!("↶ Rückgängig ({})", self.undo.len()) };
                        if ui
                            .add_enabled(!self.undo.is_empty(), egui::Button::new(label))
                            .on_hover_text("Macht die letzte Umbenennung rückgängig")
                            .clicked()
                        {
                            undo = true;
                        }
                    });
                });
            });
        if !add.is_empty() {
            self.add_paths(add);
        }
        if clear {
            self.items.clear();
            self.items_gen += 1;
        }
        if undo {
            self.run_undo();
        }
    }

    fn rules_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("rules")
            .resizable(true)
            .default_width(370.0)
            .min_width(320.0)
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 14.0, right: 10.0, top: 4.0, bottom: 8.0 }))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let s = &mut self.s;
                    section(ui, "NEUER NAME", |ui| {
                        text_field(ui, &mut s.template, "{name}");
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            for (t, tip) in [
                                ("{name}", "Bisheriger Name (ohne Endung)"),
                                ("{n}", "Fortlaufende Nummer"),
                                ("{datum}", "Aufnahme- bzw. Änderungsdatum"),
                                ("{ordner}", "Name des Ordners"),
                            ] {
                                if chip(ui, t, tip) {
                                    s.template.push_str(t);
                                }
                            }
                            if ui.small_button("zurücksetzen").clicked() {
                                s.template = "{name}".into();
                            }
                        });
                    });
                    section(ui, "NUMMERIERUNG  {n}", |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Start").color(MUTED));
                            ui.add(egui::DragValue::new(&mut s.start).range(-999_999..=999_999));
                            ui.label(RichText::new("Schritt").color(MUTED));
                            ui.add(egui::DragValue::new(&mut s.step).range(-1000..=1000));
                            ui.label(RichText::new("Stellen").color(MUTED));
                            ui.add(egui::DragValue::new(&mut s.digits).range(1..=8));
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new("Reihenfolge").color(MUTED));
                        combo(ui, "sort", &mut s.sort, &[
                            (SortBy::List, "wie in der Liste"),
                            (SortBy::Name, "nach Name (natürlich)"),
                            (SortBy::Taken, "nach Aufnahmedatum"),
                            (SortBy::Modified, "nach Änderungsdatum"),
                            (SortBy::Size, "nach Größe"),
                        ]);
                    });
                    section(ui, "DATUM  {datum}", |ui| {
                        combo(ui, "dsrc", &mut s.date_src, &[
                            (DateSource::ExifOrModified, "Aufnahmedatum (EXIF), sonst Änderungsdatum"),
                            (DateSource::Modified, "Änderungsdatum"),
                        ]);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Format").color(MUTED));
                            text_field(ui, &mut s.date_fmt, "%Y-%m-%d");
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (f, l) in [("%Y-%m-%d", "2026-11-14"), ("%Y%m%d_%H%M%S", "20261114_183000"), ("%d.%m.%Y", "14.11.2026"), ("%Y-%m", "2026-11")] {
                                if ui.small_button(l).clicked() {
                                    s.date_fmt = f.into();
                                }
                            }
                        });
                    });
                    section(ui, "SUCHEN & ERSETZEN", |ui| {
                        ui.checkbox(&mut s.replace_on, "aktiv");
                        ui.add_enabled_ui(s.replace_on, |ui| {
                            text_field(ui, &mut s.find, "Suchen …");
                            text_field(ui, &mut s.replace, "Ersetzen durch …");
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut s.regex, "Regulärer Ausdruck");
                                ui.checkbox(&mut s.ignore_case, "Groß/klein egal");
                            });
                        });
                    });
                    section(ui, "SCHREIBWEISE", |ui| {
                        combo(ui, "case", &mut s.case, &[
                            (Case::Keep, "unverändert"),
                            (Case::Lower, "alles klein"),
                            (Case::Upper, "ALLES GROSS"),
                            (Case::First, "Erster buchstabe groß"),
                            (Case::Title, "Jedes Wort Groß"),
                        ]);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut s.spaces_on, "Leerzeichen ersetzen durch");
                            ui.add_enabled(s.spaces_on, egui::TextEdit::singleline(&mut s.spaces_with).desired_width(50.0));
                        });
                    });
                    section(ui, "DATEIENDUNG", |ui| {
                        combo(ui, "ext", &mut s.ext_mode, &[
                            (ExtMode::Keep, "unverändert"),
                            (ExtMode::Lower, "klein (.jpg)"),
                            (ExtMode::Upper, "groß (.JPG)"),
                            (ExtMode::Set, "ändern zu …"),
                        ]);
                        if s.ext_mode == ExtMode::Set {
                            text_field(ui, &mut s.ext_new, "z. B. jpg");
                        }
                    });
                    if ui.button("Alle Regeln zurücksetzen").clicked() {
                        *s = Settings::default();
                    }
                });
            });
    }

    fn bottom_bar(&mut self, ctx: &egui::Context) {
        let (changes, errors) = self.stats();
        let mut go = false;
        egui::TopBottomPanel::bottom("bottom")
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 14.0, right: 14.0, top: 10.0, bottom: 12.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} Dateien", self.items.len())).color(MUTED));
                    ui.label(RichText::new("·").color(FAINT));
                    ui.label(RichText::new(format!("{changes} werden umbenannt")).color(if changes > 0 { ACCENT } else { MUTED }));
                    if errors > 0 {
                        ui.label(RichText::new("·").color(FAINT));
                        ui.label(RichText::new(format!("{errors} Probleme")).color(DANGER));
                    }
                    if let Some((m, err, t)) = &self.message {
                        if t.elapsed() < Duration::from_secs(6) {
                            ctx.request_repaint_after(Duration::from_millis(500));
                            ui.add_space(16.0);
                            ui.add(egui::Label::new(RichText::new(m).color(if *err { DANGER } else { ACCENT })).truncate());
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = changes > 0 && errors == 0;
                        let resp_go = primary_button(ui, &format!("   {changes} Dateien umbenennen   "), ok);
                        if resp_go {
                            go = true;
                        }
                        if errors > 0 {
                            ui.label(RichText::new("Erst die rot markierten Probleme beheben").size(12.5).color(DANGER));
                        }
                    });
                });
            });
        if go {
            self.confirm = true;
        }
    }

    fn central(&mut self, ctx: &egui::Context) {
        let mut remove: Option<usize> = None;
        let mut reveal: Option<PathBuf> = None;
        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 8.0, right: 14.0, top: 4.0, bottom: 4.0 }))
            .show(ctx, |ui| {
                if self.items.is_empty() {
                    empty_state(ui);
                    return;
                }
                if let Some(e) = &self.preview.settings_error {
                    ui.label(RichText::new(format!("⚠ {e}")).color(DANGER));
                }
                let spec = [-1.0, 18.0, -1.0, 190.0];
                let w = ui.available_width();
                let (hr, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
                let cols = split_cols(hr.shrink2(vec2(10.0, 0.0)), &spec);
                cell_text(ui, cols[0], "Aktueller Name", sb(12.0), MUTED, false);
                cell_text(ui, cols[2], "Neuer Name", sb(12.0), MUTED, false);
                cell_text(ui, cols[3], "Ordner / Hinweis", sb(12.0), MUTED, false);
                ui.painter().hline(hr.x_range(), hr.bottom() - 0.5, Stroke::new(1.0_f32, LINE));

                let rows = &self.preview.rows;
                let items = &self.items;
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
                    for i in range {
                        let r = &rows[i];
                        let item = &items[r.item];
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                        row_bg(ui, rect, &resp);
                        let cols = split_cols(rect.shrink2(vec2(10.0, 0.0)), &spec);
                        let old = item.name();
                        let (new_color, arrow_color) = match &r.status {
                            Status::Unchanged => (MUTED, FAINT),
                            Status::Ok => (TEXT, ACCENT),
                            Status::Error(_) => (DANGER, DANGER),
                        };
                        cell_text(ui, cols[0], &old, reg(13.5), if r.status == Status::Unchanged { MUTED } else { Color32::from_gray(185) }, false);
                        ui.painter().text(cols[1].center(), Align2::CENTER_CENTER, "→", reg(14.0), arrow_color);
                        let new_font = if r.status == Status::Ok { sb(13.5) } else { reg(13.5) };
                        cell_text(ui, cols[2], &r.new_name, new_font, new_color, false);
                        let mut hint_rect = cols[3];
                        if resp.hovered() {
                            let x = Rect::from_center_size(pos2(cols[3].right() - 8.0, cols[3].center().y), vec2(20.0, 20.0));
                            let xr = ui.interact(x, ui.id().with(("rm", r.item)), Sense::click()).on_hover_text("Aus der Liste entfernen");
                            ui.painter().text(x.center(), Align2::CENTER_CENTER, "✕", reg(13.0), if xr.hovered() { DANGER } else { MUTED });
                            if xr.clicked() {
                                remove = Some(r.item);
                            }
                            hint_rect.max.x -= 24.0;
                        }
                        match &r.status {
                            Status::Error(e) => cell_text(ui, hint_rect, e, reg(12.5), DANGER, false),
                            _ => {
                                let folder = item.path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                                cell_text(ui, hint_rect, &folder, reg(12.5), FAINT, false);
                            }
                        }
                        let path = item.path.clone();
                        let resp = resp.on_hover_text(path.display().to_string());
                        resp.context_menu(|ui| {
                            if ui.button("Im Explorer anzeigen").clicked() {
                                reveal = Some(path.clone());
                                ui.close_menu();
                            }
                            if ui.button("Aus der Liste entfernen").clicked() {
                                remove = Some(r.item);
                                ui.close_menu();
                            }
                        });
                    }
                });
            });
        if let Some(i) = remove {
            self.items.remove(i);
            self.items_gen += 1;
        }
        if let Some(p) = reveal {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm {
            return;
        }
        let (changes, _) = self.stats();
        let (mut yes, mut no) = (false, false);
        egui::Area::new(egui::Id::new("dim")).order(egui::Order::Middle).fixed_pos(pos2(0.0, 0.0)).show(ctx, |ui| {
            let r = ctx.screen_rect();
            ui.allocate_rect(r, Sense::click());
            ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(190));
        });
        egui::Window::new("confirm")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(Frame::window(&ctx.style()).fill(Color32::from_gray(10)).rounding(14.0).inner_margin(22.0).stroke(Stroke::new(1.0_f32, Color32::from_gray(40))))
            .show(ctx, |ui| {
                ui.set_max_width(440.0);
                ui.label(RichText::new(format!("{changes} Dateien umbenennen?")).font(sb(18.0)).color(TEXT));
                ui.add_space(8.0);
                ui.label(RichText::new("Du kannst das danach mit „Rückgängig“ wieder umkehren, solange die Dateien nicht anderweitig verändert wurden.").size(12.5).color(MUTED));
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "  Umbenennen  ", true) {
                        yes = true;
                    }
                    if ui.add(egui::Button::new("Abbrechen").rounding(8.0).min_size(vec2(0.0, 34.0))).clicked() {
                        no = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            no = true;
        }
        if yes {
            self.confirm = false;
            self.run_rename();
        } else if no {
            self.confirm = false;
        }
    }

    fn drag_and_drop(&mut self, ctx: &egui::Context) {
        let (hovering, dropped): (bool, Vec<PathBuf>) =
            ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect()));
        if hovering {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop")));
            let r = ctx.screen_rect();
            painter.rect_filled(r, 0.0, Color32::from_black_alpha(200));
            painter.rect_stroke(r.shrink(16.0), 16.0, Stroke::new(2.0_f32, ACCENT));
            painter.text(r.center(), Align2::CENTER_CENTER, "Loslassen zum Hinzufügen", sb(22.0), ACCENT);
        }
        if !dropped.is_empty() {
            self.add_paths(dropped);
        }
    }
}

fn collect_files(dir: &std::path::Path, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if recursive {
                collect_files(&e.path(), true, out);
            }
        } else {
            out.push(e.path());
        }
    }
}

fn empty_state(ui: &mut Ui) {
    let r = ui.available_rect_before_wrap().shrink(10.0);
    let p = ui.painter();
    p.rect_stroke(r, 16.0, Stroke::new(1.5_f32, Color32::from_gray(40)));
    p.text(r.center() - vec2(0.0, 30.0), Align2::CENTER_CENTER, "Dateien oder Ordner hierher ziehen", sb(24.0), TEXT);
    p.text(
        r.center() + vec2(0.0, 6.0),
        Align2::CENTER_CENTER,
        "oder oben „Dateien hinzufügen …“ wählen. Links stellst du die Regeln ein,",
        reg(14.0),
        MUTED,
    );
    p.text(
        r.center() + vec2(0.0, 28.0),
        Align2::CENTER_CENTER,
        "hier siehst du sofort eine Vorschau der neuen Namen.",
        reg(14.0),
        MUTED,
    );
}

impl eframe::App for App {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drag_and_drop(ctx);
        self.top_bar(ctx);
        self.rules_panel(ctx);
        self.recompute();
        self.bottom_bar(ctx);
        self.central(ctx);
        self.confirm_dialog(ctx);
    }
}

// ============================================================================ Stil
fn setup_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut sb_family = Vec::new();
    if let Ok(b) = std::fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
        fonts.font_data.insert("segoe_sb".into(), FontData::from_owned(b));
        sb_family.push("segoe_sb".to_string());
    }
    if let Ok(b) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), FontData::from_owned(b));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "segoe".into());
    }
    if let Ok(b) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
        fonts.font_data.insert("segoe_sym".into(), FontData::from_owned(b));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().push("segoe_sym".into());
    }
    sb_family.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(FontFamily::Name("sb".into()), sb_family);
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::BLACK;
    v.window_fill = Color32::from_gray(10);
    v.extreme_bg_color = Color32::from_gray(4);
    v.faint_bg_color = Color32::from_gray(8);
    v.override_text_color = Some(TEXT);
    v.window_stroke = Stroke::new(1.0_f32, Color32::from_gray(36));
    v.window_rounding = 10.0.into();
    v.menu_rounding = 8.0.into();
    v.window_shadow = egui::epaint::Shadow { offset: vec2(0.0, 8.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(200) };
    v.popup_shadow = v.window_shadow;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 70);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.text_cursor.stroke = Stroke::new(2.0_f32, ACCENT);
    v.hyperlink_color = ACCENT;
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = Color32::BLACK;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.inactive.bg_fill = Color32::from_gray(22);
    w.inactive.weak_bg_fill = Color32::from_gray(18);
    w.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_gray(34));
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.hovered.bg_fill = Color32::from_gray(34);
    w.hovered.weak_bg_fill = Color32::from_gray(30);
    w.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_gray(70));
    w.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
    w.active.bg_fill = Color32::from_gray(44);
    w.active.weak_bg_fill = Color32::from_gray(40);
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    w.open.weak_bg_fill = Color32::from_gray(24);
    for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        wv.rounding = 7.0.into();
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.menu_margin = Margin::same(8.0);
        s.interaction.tooltip_delay = 0.3;
        use egui::TextStyle::*;
        s.text_styles.insert(Body, reg(14.0));
        s.text_styles.insert(Button, reg(14.0));
        s.text_styles.insert(Small, reg(12.0));
        s.text_styles.insert(Monospace, FontId::monospace(13.0));
    });
}

fn window_icon() -> egui::IconData {
    let s = 64usize;
    let mut rgba = vec![0u8; s * s * 4];
    let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, c: Color32| {
        for y in y0..y1 {
            for x in x0..x1 {
                let o = (y * s + x) * 4;
                rgba[o..o + 4].copy_from_slice(&[c.r(), c.g(), c.b(), 255]);
            }
        }
    };
    for (k, c) in [ACCENT, ORANGE, ACCENT].iter().enumerate() {
        let y = 8 + k * 18;
        fill(4, y, 30, y + 12, Color32::from_rgb(0x5a, 0x66, 0x78));
        fill(36, y, 60, y + 12, *c);
    }
    egui::IconData { rgba, width: s as u32, height: s as u32 }
}

fn main() -> eframe::Result<()> {
    let start: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Batch-Umbenenner")
            .with_inner_size([1360.0, 840.0])
            .with_min_inner_size([960.0, 560.0])
            .with_drag_and_drop(true)
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native("Batch-Umbenenner", options, Box::new(|cc| Ok(Box::new(App::new(cc, start)))))
}
