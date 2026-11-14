//! Laufwerks-Info – SMART-Werte, Temperaturen, Partitionen und Tempotest für alle Laufwerke.
#![windows_subsystem = "windows"]

mod bericht;
#[cfg(not(windows))]
mod demo;
#[cfg(feature = "screenshot")]
mod foto;
mod geraete;
mod smart;
mod tempo;

use bericht::{bytes, komma, rate, stunden_text, tausender};
use eframe::egui::{
    self, pos2, text::LayoutJob, text::TextWrapping, vec2, Align, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Galley, Layout, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui,
};
use geraete::{Laufwerk, Smart};
use smart::Zustand;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(0x3d, 0xd6, 0xf5);
const ORANGE: Color32 = Color32::from_rgb(0xff, 0xa9, 0x4d);
const DANGER: Color32 = Color32::from_rgb(0xe0, 0x3e, 0x5c);
const GREEN: Color32 = Color32::from_rgb(0x4c, 0xe0, 0x8f);
const TEXT: Color32 = Color32::from_gray(232);
const MUTED: Color32 = Color32::from_gray(140);
const FAINT: Color32 = Color32::from_gray(75);
const LINE: Color32 = Color32::from_gray(26);
const CARD: Color32 = Color32::from_gray(8);
const ROW_H: f32 = 30.0;
const ABFRAGE: Duration = Duration::from_secs(5);
const VERLAUF_SEK: f64 = 600.0;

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
fn primary_button(ui: &mut Ui, text: &str, enabled: bool, farbe: Color32) -> bool {
    let b = egui::Button::new(RichText::new(text).font(sb(14.0)).color(if enabled { Color32::BLACK } else { MUTED }))
        .fill(if enabled { farbe } else { Color32::from_gray(22) })
        .rounding(8.0)
        .min_size(vec2(0.0, 34.0));
    ui.add_enabled(enabled, b).clicked()
}
fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, LINE))
        .rounding(12.0)
        .inner_margin(Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(sb(11.5)).color(MUTED));
            ui.add_space(6.0);
            add(ui);
        });
    ui.add_space(12.0);
}
fn chip(ui: &mut Ui, text: &str) {
    Frame::none()
        .fill(Color32::from_gray(14))
        .stroke(Stroke::new(1.0_f32, Color32::from_gray(30)))
        .rounding(20.0)
        .inner_margin(Margin::symmetric(10.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(reg(12.5)).color(Color32::from_gray(190)));
        });
}
fn zustand_farbe(z: Zustand) -> Color32 {
    match z {
        Zustand::Gut => GREEN,
        Zustand::Vorsicht => ORANGE,
        Zustand::Schlecht => DANGER,
        Zustand::Unbekannt => MUTED,
    }
}
fn temp_farbe(t: i32, warn: Option<i32>) -> Color32 {
    match warn {
        Some(w) if t >= w => DANGER,
        Some(w) if t >= w - 10 => ORANGE,
        None if t >= 70 => DANGER,
        None if t >= 55 => ORANGE,
        _ => TEXT,
    }
}
/// Ring-Anzeige (0..1), beginnt oben, im Uhrzeigersinn.
fn ring(p: &egui::Painter, c: Pos2, r: f32, anteil: f32, farbe: Color32, breite: f32) {
    p.circle_stroke(c, r, Stroke::new(breite, Color32::from_gray(28)));
    let a = anteil.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let n = (64.0 * a).ceil().max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let w = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * a * i as f32 / n as f32;
            c + vec2(w.cos(), w.sin()) * r
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(breite, farbe)));
}
fn balken(p: &egui::Painter, r: Rect, anteil: f32, farbe: Color32) {
    p.rect_filled(r, r.height() / 2.0, Color32::from_gray(22));
    let w = (r.width() * anteil.clamp(0.0, 1.0)).max(if anteil > 0.0 { r.height() } else { 0.0 });
    if w > 0.0 {
        p.rect_filled(Rect::from_min_size(r.min, vec2(w, r.height())), r.height() / 2.0, farbe);
    }
}

// ============================================================================ App
#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Smart,
    Details,
    Tempo,
}

#[derive(Default)]
struct Geteilt {
    laufwerke: Option<Vec<Laufwerk>>,
    generation: u64,
}

struct TempoLauf {
    laufwerk: String,
    stop: Arc<AtomicBool>,
    stand: Arc<Mutex<tempo::Stand>>,
}

struct App {
    geteilt: Arc<Mutex<Geteilt>>,
    neu_lesen: Arc<AtomicBool>,
    live: Arc<AtomicBool>,
    admin: bool,
    laufwerke: Vec<Laufwerk>,
    generation: u64,
    aktualisiert: Option<Instant>,
    verlauf: HashMap<String, VecDeque<(f64, i32)>>,
    start: Instant,
    auswahl: Option<String>,
    tab: Tab,
    tempo_buchstabe: Option<char>,
    tempo_groesse: u64,
    tempo_dauer: u64,
    tempo: Option<TempoLauf>,
    meldung: Option<(String, Instant)>,
    #[cfg(feature = "screenshot")]
    foto: Option<(String, u32)>,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        setup_style(&cc.egui_ctx);
        let admin = geraete::ist_admin();
        let geteilt = Arc::new(Mutex::new(Geteilt::default()));
        let neu_lesen = Arc::new(AtomicBool::new(false));
        let live = Arc::new(AtomicBool::new(true));
        abfrage_starten(cc.egui_ctx.clone(), geteilt.clone(), neu_lesen.clone(), live.clone(), admin);
        App {
            geteilt,
            neu_lesen,
            live,
            admin,
            laufwerke: Vec::new(),
            generation: 0,
            aktualisiert: None,
            verlauf: HashMap::new(),
            start: Instant::now(),
            auswahl: None,
            tab: Tab::Smart,
            tempo_buchstabe: None,
            tempo_groesse: 1024,
            tempo_dauer: 5,
            tempo: None,
            meldung: None,
            #[cfg(feature = "screenshot")]
            foto: std::env::args().skip_while(|a| a != "--screenshot").nth(1).map(|p| (p, 0)),
        }
    }

    fn uebernehmen(&mut self) {
        let neu = {
            let g = self.geteilt.lock().unwrap();
            if g.generation == self.generation {
                return;
            }
            self.generation = g.generation;
            g.laufwerke.clone()
        };
        let Some(neu) = neu else { return };
        let jetzt = self.start.elapsed().as_secs_f64();
        for l in &neu {
            if let Some(t) = l.temperatur() {
                let v = self.verlauf.entry(l.schluessel()).or_default();
                v.push_back((jetzt, t));
                while v.front().is_some_and(|(z, _)| jetzt - z > VERLAUF_SEK + 30.0) {
                    v.pop_front();
                }
            }
        }
        if self.auswahl.as_ref().map_or(true, |a| !neu.iter().any(|l| &l.schluessel() == a)) {
            self.auswahl = neu.iter().find(|l| !l.kein_medium).or(neu.first()).map(|l| l.schluessel());
        }
        self.laufwerke = neu;
        self.aktualisiert = Some(Instant::now());
    }

    fn flash(&mut self, text: impl Into<String>) {
        self.meldung = Some((text.into(), Instant::now()));
    }

    fn tempo_laeuft(&self) -> bool {
        self.tempo.as_ref().is_some_and(|t| !t.stand.lock().map(|s| s.fertig).unwrap_or(true))
    }

    // ------------------------------------------------------------------ Kopfzeile
    fn top_bar(&mut self, ctx: &egui::Context) {
        let mut kopieren = false;
        let mut neustart = false;
        egui::TopBottomPanel::top("top")
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 14.0, right: 14.0, top: 10.0, bottom: 10.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 18.0), Sense::hover());
                    logo(ui.painter(), r);
                    ui.label(RichText::new("Laufwerks-Info").font(sb(16.0)).color(TEXT));
                    ui.add_space(18.0);
                    if ui.button("↻ Neu lesen").on_hover_text("Alle Laufwerke sofort neu abfragen (auch schlafende Festplatten)").clicked() {
                        self.neu_lesen.store(true, Ordering::Relaxed);
                    }
                    if ui.add_enabled(!self.laufwerke.is_empty(), egui::Button::new("Bericht kopieren")).on_hover_text("Alle Werte als Text in die Zwischenablage").clicked() {
                        kopieren = true;
                    }
                    let mut live = self.live.load(Ordering::Relaxed);
                    if ui.checkbox(&mut live, "Live").on_hover_text("Alle 5 Sekunden neu lesen (Festplatten nur alle 5 Minuten, damit sie schlafen dürfen)").changed() {
                        self.live.store(live, Ordering::Relaxed);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.admin {
                            ui.label(RichText::new("Administrator").font(reg(12.5)).color(MUTED));
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, GREEN);
                        } else {
                            let b = egui::Button::new(RichText::new("🛡 Als Administrator neu starten").font(sb(13.0)).color(Color32::BLACK)).fill(ORANGE).rounding(8.0);
                            if ui.add(b).on_hover_text("SMART-Werte liefert Windows nur mit Administratorrechten").clicked() {
                                neustart = true;
                            }
                        }
                        if let Some(t) = self.aktualisiert {
                            ui.add_space(14.0);
                            let s = t.elapsed().as_secs();
                            let txt = if s < 2 { "gerade gelesen".to_string() } else { format!("vor {s} s gelesen") };
                            ui.label(RichText::new(txt).font(reg(12.5)).color(FAINT));
                        }
                    });
                });
            });
        if kopieren {
            let t = bericht::text(&self.laufwerke, self.admin);
            ctx.output_mut(|o| o.copied_text = t);
            self.flash("Bericht in die Zwischenablage kopiert");
        }
        if neustart {
            if geraete::als_admin_neu_starten() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.flash("Neustart als Administrator abgebrochen");
            }
        }
    }

    // ------------------------------------------------------------------ Liste links
    fn liste(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("liste")
            .resizable(true)
            .default_width(318.0)
            .min_width(270.0)
            .max_width(460.0)
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 14.0, right: 10.0, top: 4.0, bottom: 10.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("LAUFWERKE ({})", self.laufwerke.len())).font(sb(11.5)).color(MUTED));
                ui.add_space(6.0);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let mut neu = None;
                    for l in &self.laufwerke {
                        let gewaehlt = self.auswahl.as_deref() == Some(l.schluessel().as_str());
                        if laufwerk_karte(ui, l, gewaehlt).clicked() {
                            neu = Some(l.schluessel());
                        }
                        ui.add_space(8.0);
                    }
                    if let Some(n) = neu {
                        self.auswahl = Some(n);
                        self.tempo_buchstabe = None;
                    }
                });
            });
    }

    // ------------------------------------------------------------------ Hauptbereich
    fn hauptbereich(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 12.0, right: 18.0, top: 4.0, bottom: 12.0 }))
            .show(ctx, |ui| {
                if self.laufwerke.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new(if self.generation == 0 { "Laufwerke werden gelesen …" } else { "Keine Laufwerke gefunden." }).font(reg(16.0)).color(MUTED));
                    });
                    return;
                }
                let Some(idx) = self.laufwerke.iter().position(|l| Some(l.schluessel()) == self.auswahl) else { return };
                let l = self.laufwerke[idx].clone();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if !self.admin {
                        hinweis_box(ui, ORANGE, "Ohne Administratorrechte gibt Windows keine SMART-Werte heraus. Modell, Partitionen, Belegung, Tempotest und – je nach Treiber – die Temperatur funktionieren trotzdem.");
                    }
                    self.kopf(ui, &l);
                    self.kacheln(ui, &l);
                    let b = l.bewertung();
                    for h in &b.hinweise {
                        hinweis_box(ui, zustand_farbe(b.zustand), h);
                    }
                    self.temperaturverlauf(ui, &l);
                    self.tabs(ui);
                    match self.tab {
                        Tab::Smart => smart_tabelle(ui, &l),
                        Tab::Details => details(ui, &l),
                        Tab::Tempo => self.tempotest(ui, &l),
                    }
                });
            });
    }

    fn kopf(&self, ui: &mut Ui, l: &Laufwerk) {
        ui.add_space(2.0);
        if !l.hersteller.is_empty() {
            ui.label(RichText::new(l.hersteller.to_uppercase()).font(sb(11.5)).color(ACCENT));
        }
        ui.label(RichText::new(&l.modell).font(sb(26.0)).color(TEXT));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            chip(ui, &l.art());
            if !l.kein_medium {
                chip(ui, &bytes(l.groesse as u128));
            }
            if !l.firmware.is_empty() {
                chip(ui, &format!("Firmware {}", l.firmware));
            }
            if !l.seriennummer.is_empty() {
                chip(ui, &format!("S/N {}", l.seriennummer));
            }
            chip(ui, &format!("Datenträger {}", l.nummer));
            for v in &l.volumes {
                chip(ui, &format!("{}:", v.buchstabe));
            }
        });
        ui.add_space(14.0);
    }

    fn kacheln(&self, ui: &mut Ui, l: &Laufwerk) {
        let b = l.bewertung();
        let (warn, krit) = l.temp_grenzen();
        let gap = 10.0;
        let avail = ui.available_width();
        let passt = (((avail + gap) / (150.0 + gap)).floor() as usize).max(2);
        let cols = if passt >= 6 { 6 } else if passt >= 3 { 3 } else { 2 };
        let w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
        let h = 96.0;

        let mut tiles: Vec<Box<dyn Fn(&mut Ui, f32)>> = Vec::new();
        {
            let b = b.clone();
            tiles.push(Box::new(move |ui, w| {
                let wert = b.zustand.text().to_string();
                let unter = match b.prozent {
                    Some(p) => format!("Lebensdauer {p} %"),
                    None if b.zustand == Zustand::Unbekannt => "keine SMART-Werte".into(),
                    None => "nach SMART-Werten".into(),
                };
                let ringwert = b.prozent.map(|p| (p as f32 / 100.0, zustand_farbe(b.zustand)));
                kachel(ui, w, h, "ZUSTAND", &wert, zustand_farbe(b.zustand), &unter, ringwert);
            }));
        }
        let t = l.temperatur();
        tiles.push(Box::new(move |ui, w| {
            let (wert, farbe) = match t {
                Some(t) => (format!("{t} °C"), temp_farbe(t, warn)),
                None => ("–".into(), MUTED),
            };
            let unter = match (warn, krit) {
                (Some(w), Some(k)) => format!("Warn. {w} · krit. {k} °C"),
                (Some(w), None) => format!("Warnung ab {w} °C"),
                _ => "Grenzwerte unbekannt".into(),
            };
            let ringfarbe = if farbe == TEXT { ACCENT } else { farbe };
            let ringwert = t.map(|t| ((t as f32 - 20.0) / ((krit.or(warn).unwrap_or(80)) as f32 - 20.0), ringfarbe));
            kachel(ui, w, h, "TEMPERATUR", &wert, farbe, &unter, ringwert);
        }));
        let st = l.stunden();
        tiles.push(Box::new(move |ui, w| {
            let (wert, unter) = match st {
                Some(s) => {
                    let tage = s as f64 / 24.0;
                    (format!("{} h", tausender(s)), if tage >= 365.0 { format!("≈ {} Jahre", komma(tage / 365.25, 1)) } else { format!("≈ {} Tage", komma(tage, 0)) })
                }
                None => ("–".into(), String::new()),
            };
            kachel(ui, w, h, "BETRIEBSSTUNDEN", &wert, TEXT, &unter, None);
        }));
        let ge = l.geschrieben();
        tiles.push(Box::new(move |ui, w| {
            let (wert, unter) = match ge {
                Some((b, ca)) => (bytes(b), if ca { "≈ LBAs × 512 Byte".into() } else { "seit Herstellung".into() }),
                None => ("–".into(), String::new()),
            };
            kachel(ui, w, h, "GESCHRIEBEN", &wert, TEXT, &unter, None);
        }));
        let gl = l.gelesen();
        tiles.push(Box::new(move |ui, w| {
            let (wert, unter) = match gl {
                Some((b, ca)) => (bytes(b), if ca { "≈ LBAs × 512 Byte".into() } else { "seit Herstellung".into() }),
                None => ("–".into(), String::new()),
            };
            kachel(ui, w, h, "GELESEN", &wert, TEXT, &unter, None);
        }));
        let ein = l.einschaltungen();
        let belegt = l.belegt();
        tiles.push(Box::new(move |ui, w| match belegt {
            Some((b, g)) => {
                let a = b as f32 / g.max(1) as f32;
                let farbe = if a > 0.9 { DANGER } else if a > 0.8 { ORANGE } else { ACCENT };
                kachel(ui, w, h, "BELEGT", &format!("{} %", (a * 100.0).round()), TEXT, &format!("{} frei", bytes((g - b) as u128)), Some((a, farbe)));
            }
            None => {
                let wert = ein.map(tausender).unwrap_or("–".into());
                kachel(ui, w, h, "EINSCHALTVORGÄNGE", &wert, TEXT, "", None);
            }
        }));

        for reihe in tiles.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for t in reihe {
                    t(ui, w);
                }
            });
            ui.add_space(gap);
        }
        ui.add_space(2.0);
    }

    fn temperaturverlauf(&self, ui: &mut Ui, l: &Laufwerk) {
        let leer = VecDeque::new();
        let v = self.verlauf.get(&l.schluessel()).unwrap_or(&leer);
        let (warn, _) = l.temp_grenzen();
        let jetzt = self.start.elapsed().as_secs_f64();
        section(ui, "TEMPERATURVERLAUF · LETZTE 10 MINUTEN", |ui| {
            temp_graph(ui, v, jetzt, warn);
        });
    }

    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (t, name) in [(Tab::Smart, "SMART-Werte"), (Tab::Details, "Laufwerk & Partitionen"), (Tab::Tempo, "Tempotest")] {
                let aktiv = self.tab == t;
                let b = egui::Button::new(RichText::new(name).font(sb(13.5)).color(if aktiv { ACCENT } else { MUTED }))
                    .fill(if aktiv { Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 22) } else { Color32::TRANSPARENT })
                    .stroke(if aktiv { Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 70)) } else { Stroke::NONE })
                    .rounding(8.0)
                    .min_size(vec2(0.0, 32.0));
                if ui.add(b).clicked() {
                    self.tab = t;
                }
            }
        });
        ui.add_space(10.0);
    }

    // ------------------------------------------------------------------ Tempotest
    fn tempotest(&mut self, ui: &mut Ui, l: &Laufwerk) {
        let laeuft = self.tempo_laeuft();
        if l.volumes.is_empty() {
            section(ui, "TEMPOTEST", |ui| {
                ui.label(RichText::new("Dieses Laufwerk hat kein Volume mit Laufwerksbuchstaben. Der Tempotest schreibt eine Testdatei und braucht deshalb einen Laufwerksbuchstaben.").color(MUTED));
            });
            return;
        }
        if self.tempo_buchstabe.map_or(true, |b| !l.volumes.iter().any(|v| v.buchstabe == b)) {
            // größtes Volume vorwählen
            self.tempo_buchstabe = l.volumes.iter().max_by_key(|v| v.gesamt).map(|v| v.buchstabe);
        }
        let buchstabe = self.tempo_buchstabe.unwrap();
        let vol = l.volumes.iter().find(|v| v.buchstabe == buchstabe).unwrap().clone();
        let ordner = tempo::testordner(buchstabe);
        let noetig = self.tempo_groesse * (1 << 20) + (512 << 20);
        let platz_ok = vol.frei >= noetig;
        let mut starten = false;
        let mut abbrechen = false;

        section(ui, "TEMPOTEST", |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 34.0;
                ui.set_min_height(34.0);
                ui.label(RichText::new("Volume").color(MUTED));
                egui::ComboBox::from_id_salt("tempo_vol")
                    .width(170.0)
                    .selected_text(format!("{}:  {}", buchstabe, vol.name))
                    .show_ui(ui, |ui| {
                        for v in &l.volumes {
                            ui.selectable_value(&mut self.tempo_buchstabe, Some(v.buchstabe), format!("{}:  {}  ({} frei)", v.buchstabe, v.name, bytes(v.frei as u128)));
                        }
                    });
                ui.add_space(10.0);
                ui.label(RichText::new("Testdatei").color(MUTED));
                egui::ComboBox::from_id_salt("tempo_gr")
                    .width(96.0)
                    .selected_text(groesse_text(self.tempo_groesse))
                    .show_ui(ui, |ui| {
                        for g in [256u64, 1024, 4096, 16384] {
                            ui.selectable_value(&mut self.tempo_groesse, g, groesse_text(g));
                        }
                    });
                ui.add_space(10.0);
                ui.label(RichText::new("Dauer je Test").color(MUTED));
                egui::ComboBox::from_id_salt("tempo_dauer")
                    .width(70.0)
                    .selected_text(format!("{} s", self.tempo_dauer))
                    .show_ui(ui, |ui| {
                        for d in [3u64, 5, 10, 20] {
                            ui.selectable_value(&mut self.tempo_dauer, d, format!("{d} s"));
                        }
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if laeuft {
                        if primary_button(ui, "■  Abbrechen", true, DANGER) {
                            abbrechen = true;
                        }
                    } else if primary_button(ui, "▶  Test starten", platz_ok, ACCENT) {
                        starten = true;
                    }
                });
            });
            ui.add_space(6.0);
            let txt = if platz_ok {
                format!(
                    "Schreibt {} nach {} und löscht sie danach. Der Windows-Dateicache wird umgangen; Ergebnisse in MB/s (1 MB = 10⁶ Byte). Läuft parallel viel auf dem Laufwerk, sinken die Werte.",
                    groesse_text(self.tempo_groesse),
                    ordner.display()
                )
            } else {
                format!("Zu wenig freier Platz auf {buchstabe}: (nötig: {}).", bytes(noetig as u128))
            };
            ui.label(RichText::new(txt).font(reg(12.5)).color(if platz_ok { FAINT } else { ORANGE }));
        });

        if starten {
            let stop = Arc::new(AtomicBool::new(false));
            let stand = Arc::new(Mutex::new(tempo::Stand { phase: "Start".into(), ..Default::default() }));
            let (s2, st2, ctx) = (stop.clone(), stand.clone(), ui.ctx().clone());
            let (gr, dauer) = (self.tempo_groesse << 20, Duration::from_secs(self.tempo_dauer));
            let o = ordner.clone();
            std::thread::spawn(move || {
                let rp = move || ctx.request_repaint();
                tempo::ausfuehren(&o, gr, dauer, &s2, &st2, &rp);
            });
            self.tempo = Some(TempoLauf { laufwerk: l.schluessel(), stop, stand });
        }
        if abbrechen {
            if let Some(t) = &self.tempo {
                t.stop.store(true, Ordering::Relaxed);
            }
        }

        let stand = self.tempo.as_ref().filter(|t| t.laufwerk == l.schluessel()).and_then(|t| t.stand.lock().ok().map(|s| s.clone()));
        if let Some(t) = &self.tempo {
            if t.laufwerk != l.schluessel() && laeuft {
                hinweis_box(ui, ACCENT, "Ein Tempotest läuft gerade auf einem anderen Laufwerk.");
            }
        }
        tempo_ergebnisse(ui, stand.as_ref());
    }
}

fn groesse_text(mib: u64) -> String {
    if mib >= 1024 {
        format!("{} GiB", mib / 1024)
    } else {
        format!("{mib} MiB")
    }
}

fn hinweis_box(ui: &mut Ui, farbe: Color32, text: &str) {
    Frame::none()
        .fill(farbe.gamma_multiply(0.08))
        .stroke(Stroke::new(1.0_f32, farbe.gamma_multiply(0.45)))
        .rounding(10.0)
        .inner_margin(Margin::symmetric(12.0, 9.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, farbe);
                ui.add(egui::Label::new(RichText::new(text).font(reg(13.5)).color(TEXT)).wrap());
            });
        });
    ui.add_space(10.0);
}

fn logo(p: &egui::Painter, r: Rect) {
    let body = Rect::from_min_size(r.min + vec2(0.0, 2.0), vec2(r.width(), r.height() - 4.0));
    p.rect_filled(body, 3.5, Color32::from_gray(70));
    p.rect_filled(Rect::from_min_size(body.min + vec2(3.0, 3.0), vec2(body.width() - 6.0, 3.5)), 1.5, ACCENT);
    p.rect_filled(Rect::from_min_size(body.min + vec2(3.0, 8.0), vec2((body.width() - 6.0) * 0.6, 3.5)), 1.5, ORANGE);
    p.circle_filled(pos2(body.right() - 4.5, body.bottom() - 3.5), 1.6, GREEN);
}

fn kachel(ui: &mut Ui, w: f32, h: f32, label: &str, wert: &str, farbe: Color32, unter: &str, ring_wert: Option<(f32, Color32)>) {
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 12.0, CARD);
    p.rect_stroke(r, 12.0, Stroke::new(1.0_f32, LINE));
    let ring_platz = if ring_wert.is_some() { 58.0 } else { 0.0 };
    let tw = r.width() - 28.0 - ring_platz;
    let g = elided(ui.ctx(), label, sb(11.0), MUTED, tw);
    p.galley(r.left_top() + vec2(14.0, 13.0), g, MUTED);
    let g = elided(ui.ctx(), wert, sb(24.0), farbe, tw);
    p.galley(r.left_top() + vec2(14.0, 32.0), g, farbe);
    if !unter.is_empty() {
        let g = elided(ui.ctx(), unter, reg(12.0), MUTED, r.width() - 28.0 - ring_platz * 0.3);
        let y = r.bottom() - 12.0 - g.size().y;
        p.galley(pos2(r.left() + 14.0, y), g, MUTED);
    }
    if let Some((a, c)) = ring_wert {
        ring(p, pos2(r.right() - 36.0, r.top() + 40.0), 19.0, a, c, 5.0);
    }
}

fn laufwerk_karte(ui: &mut Ui, l: &Laufwerk, gewaehlt: bool) -> egui::Response {
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(vec2(w, 84.0), Sense::click());
    let p = ui.painter();
    let (bg, rand) = if gewaehlt {
        (Color32::from_gray(14), Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 150)))
    } else if resp.hovered() {
        (Color32::from_gray(12), Stroke::new(1.0_f32, Color32::from_gray(40)))
    } else {
        (CARD, Stroke::new(1.0_f32, Color32::from_gray(22)))
    };
    p.rect_filled(r, 12.0, bg);
    p.rect_stroke(r, 12.0, rand);
    if gewaehlt {
        p.rect_filled(Rect::from_min_size(r.min + vec2(0.0, 16.0), vec2(3.0, r.height() - 32.0)), 1.5, ACCENT);
    }
    let inner = r.shrink2(vec2(14.0, 11.0));
    let b = l.bewertung();
    // Zeile 1: Modell + Temperatur
    let temp = l.temperatur();
    let tw = if let Some(t) = temp {
        let (warn, _) = l.temp_grenzen();
        let g = elided(ui.ctx(), &format!("{t} °C"), sb(14.0), temp_farbe(t, warn), 80.0);
        let x = inner.right() - g.size().x;
        let gw = g.size().x;
        p.galley(pos2(x, inner.top()), g, TEXT);
        gw + 10.0
    } else {
        0.0
    };
    let farbe_name = if l.kein_medium { MUTED } else { TEXT };
    let g = elided(ui.ctx(), &l.modell, sb(14.5), farbe_name, inner.width() - tw);
    p.galley(inner.left_top(), g, farbe_name);
    // Zeile 2: Größe · Art · Buchstaben
    let mut zeile2 = if l.kein_medium { format!("kein Medium · {}", l.bus_text()) } else { format!("{} · {}", bytes(l.groesse as u128), l.art()) };
    if !l.volumes.is_empty() {
        let b: Vec<String> = l.volumes.iter().map(|v| format!("{}:", v.buchstabe)).collect();
        zeile2.push_str(&format!(" · {}", b.join(" ")));
    }
    let g = elided(ui.ctx(), &zeile2, reg(12.5), MUTED, inner.width());
    p.galley(inner.left_top() + vec2(0.0, 22.0), g, MUTED);
    // Zeile 3: Zustand + Belegung
    let y3 = inner.bottom() - 9.0;
    let zf = zustand_farbe(b.zustand);
    p.circle_filled(pos2(inner.left() + 4.0, y3), 4.0, zf);
    let zt = match (b.zustand, b.prozent) {
        (Zustand::Unbekannt, _) => match &l.smart {
            Smart::Keine(_) | Smart::Ausgelassen => "keine SMART-Werte".to_string(),
            _ => "Unbekannt".into(),
        },
        (z, Some(pz)) => format!("{} · {pz} %", z.text()),
        (z, None) => z.text().to_string(),
    };
    p.text(pos2(inner.left() + 14.0, y3), Align2::LEFT_CENTER, zt, reg(12.5), if b.zustand == Zustand::Unbekannt { FAINT } else { zf });
    if let Some((belegt, gesamt)) = l.belegt() {
        let a = belegt as f32 / gesamt.max(1) as f32;
        let bw = (inner.width() * 0.34).min(110.0);
        let br = Rect::from_min_size(pos2(inner.right() - bw, y3 - 2.5), vec2(bw, 5.0));
        balken(p, br, a, if a > 0.9 { DANGER } else if a > 0.8 { ORANGE } else { ACCENT.gamma_multiply(0.8) });
        p.text(pos2(br.left() - 8.0, y3), Align2::RIGHT_CENTER, format!("{} %", (a * 100.0).round()), reg(11.5), FAINT);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn temp_graph(ui: &mut Ui, v: &VecDeque<(f64, i32)>, jetzt: f64, warn: Option<i32>) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 120.0), Sense::hover());
    let p = ui.painter();
    let punkte: Vec<(f64, i32)> = v.iter().copied().filter(|(t, _)| jetzt - t <= VERLAUF_SEK).collect();
    if punkte.is_empty() {
        p.text(r.center(), Align2::CENTER_CENTER, "Keine Temperatur verfügbar", reg(13.0), FAINT);
        return;
    }
    let min = punkte.iter().map(|x| x.1).min().unwrap();
    let max = punkte.iter().map(|x| x.1).max().unwrap();
    let mut lo = ((min - 4) as f32 / 5.0).floor() * 5.0;
    let mut hi = ((max + 4) as f32 / 5.0).ceil() * 5.0;
    if let Some(wt) = warn {
        if (wt as f32) <= hi + 12.0 {
            hi = hi.max(wt as f32 + 3.0);
        }
    }
    if hi - lo < 10.0 {
        lo -= 5.0;
        hi += 5.0;
    }
    let plot = Rect::from_min_max(pos2(r.left() + 38.0, r.top() + 6.0), pos2(r.right() - 6.0, r.bottom() - 20.0));
    let x_of = |t: f64| plot.left() + plot.width() * (1.0 - ((jetzt - t) / VERLAUF_SEK) as f32);
    let y_of = |c: f32| plot.bottom() - plot.height() * (c - lo) / (hi - lo);
    // Raster
    let schritt = if hi - lo > 40.0 { 10.0 } else { 5.0 };
    let mut c = (lo / schritt).ceil() * schritt;
    while c <= hi {
        let y = y_of(c);
        p.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.0_f32, Color32::from_gray(20)));
        p.text(pos2(plot.left() - 8.0, y), Align2::RIGHT_CENTER, format!("{c:.0}°"), reg(11.0), FAINT);
        c += schritt;
    }
    for (t, txt) in [(VERLAUF_SEK, "−10 min"), (VERLAUF_SEK / 2.0, "−5 min"), (0.0, "jetzt")] {
        let x = x_of(jetzt - t);
        let anker = if t == 0.0 { Align2::RIGHT_TOP } else if t == VERLAUF_SEK { Align2::LEFT_TOP } else { Align2::CENTER_TOP };
        p.text(pos2(x, plot.bottom() + 5.0), anker, txt, reg(11.0), FAINT);
    }
    if let Some(wt) = warn {
        let y = y_of(wt as f32);
        if y >= plot.top() {
            p.extend(Shape::dashed_line(&[pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.0_f32, ORANGE.gamma_multiply(0.6)), 6.0, 5.0));
            p.text(pos2(plot.right() - 4.0, y - 3.0), Align2::RIGHT_BOTTOM, format!("Warnung {wt} °C"), reg(11.0), ORANGE.gamma_multiply(0.8));
        }
    }
    let pts: Vec<Pos2> = punkte.iter().map(|(t, c)| pos2(x_of(*t).max(plot.left()), y_of(*c as f32))).collect();
    let letzte = punkte.last().unwrap().1;
    let farbe = temp_farbe(letzte, warn);
    let linie = if farbe == TEXT { ACCENT } else { farbe };
    if pts.len() >= 2 {
        for w2 in pts.windows(2) {
            let quad = vec![w2[0], w2[1], pos2(w2[1].x, plot.bottom()), pos2(w2[0].x, plot.bottom())];
            p.add(Shape::convex_polygon(quad, linie.gamma_multiply(0.10), Stroke::NONE));
        }
        p.add(Shape::line(pts.clone(), Stroke::new(2.0_f32, linie)));
    }
    let lp = *pts.last().unwrap();
    p.circle_filled(lp, 6.0, linie.gamma_multiply(0.25));
    p.circle_filled(lp, 3.5, linie);
    if pts.len() < 3 {
        p.text(plot.center(), Align2::CENTER_CENTER, "Der Verlauf entsteht, solange das Programm läuft", reg(12.5), MUTED);
    }
}

struct Zeile {
    zustand: Option<Zustand>,
    name: String,
    wert: String,
    roh: String,
}
fn z(zustand: Option<Zustand>, name: &str, wert: String, roh: String) -> Zeile {
    Zeile { zustand, name: name.into(), wert, roh }
}

fn smart_tabelle(ui: &mut Ui, l: &Laufwerk) {
    match &l.smart {
        Smart::Keine(grund) => {
            section(ui, "SMART", |ui| {
                ui.label(RichText::new(grund).font(reg(14.0)).color(MUTED));
            });
        }
        Smart::Ausgelassen => {
            section(ui, "SMART", |ui| {
                ui.label(RichText::new("Noch nicht gelesen (Festplatte wird nur alle 5 Minuten abgefragt). „Neu lesen“ fragt sofort ab.").color(MUTED));
            });
        }
        Smart::Nvme { log, .. } => {
            let (warn, _) = l.temp_grenzen();
            let gut = |b: bool, sonst: Zustand| Some(if b { Zustand::Gut } else { sonst });
            let mut rows = vec![
                z(
                    gut(log.kritisch == 0, Zustand::Schlecht),
                    "Kritische Warnungen",
                    if log.kritisch == 0 {
                        "keine".into()
                    } else {
                        smart::NVME_WARNUNGEN.iter().enumerate().filter(|(b, _)| log.kritisch & (1 << b) != 0).map(|(_, t)| *t).collect::<Vec<_>>().join(", ")
                    },
                    format!("0x{:02X}", log.kritisch),
                ),
                z(
                    log.temp.map(|t| if temp_farbe(t, warn) == DANGER { Zustand::Vorsicht } else { Zustand::Gut }),
                    "Temperatur",
                    log.temp.map(|t| format!("{t} °C")).unwrap_or("–".into()),
                    log.temp.map(|t| format!("{} K", t + 273)).unwrap_or_default(),
                ),
                z(gut(log.reserve >= log.reserve_schwelle, Zustand::Schlecht), "Verfügbare Reserve", format!("{} %", log.reserve), log.reserve.to_string()),
                z(None, "Reserve-Schwelle", format!("{} %", log.reserve_schwelle), log.reserve_schwelle.to_string()),
                z(gut(log.abnutzung < 90, Zustand::Vorsicht), "Abnutzung (Percentage Used)", format!("{} %", log.abnutzung), log.abnutzung.to_string()),
                z(None, "Gelesene Daten", bytes(log.gelesen), tausender(log.gelesen / 512_000)),
                z(None, "Geschriebene Daten", bytes(log.geschrieben), tausender(log.geschrieben / 512_000)),
                z(None, "Lesebefehle", tausender(log.lesebefehle), String::new()),
                z(None, "Schreibbefehle", tausender(log.schreibbefehle), String::new()),
                z(None, "Controller beschäftigt", format!("{} min", tausender(log.beschaeftigt_min)), String::new()),
                z(None, "Einschaltvorgänge", tausender(log.einschaltungen), String::new()),
                z(None, "Betriebsstunden", stunden_text(log.stunden), String::new()),
                z(None, "Unsichere Abschaltungen", tausender(log.unsicher), String::new()),
                z(gut(log.medienfehler == 0, Zustand::Vorsicht), "Medien- und Integritätsfehler", tausender(log.medienfehler), String::new()),
                z(None, "Einträge im Fehlerprotokoll", tausender(log.fehlerlog), String::new()),
                z(gut(log.warn_min == 0, Zustand::Vorsicht), "Zeit über Warntemperatur", format!("{} min", tausender(log.warn_min as u128)), String::new()),
                z(gut(log.krit_min == 0, Zustand::Schlecht), "Zeit über kritischer Temperatur", format!("{} min", tausender(log.krit_min as u128)), String::new()),
            ];
            for (n, t) in &log.sensoren {
                rows.push(z(None, &format!("Temperatursensor {n}"), format!("{t} °C"), format!("{} K", t + 273)));
            }
            for stufe in 0..2 {
                let (anz, sek) = (log.drossel[stufe], log.drossel[stufe + 2]);
                rows.push(z(
                    None,
                    &format!("Thermische Drosselung Stufe {}", stufe + 1),
                    if anz == 0 { "nie".into() } else { format!("{}× · {} s gesamt", tausender(anz as u128), tausender(sek as u128)) },
                    String::new(),
                ));
            }
            section(ui, "SMART · NVME-GESUNDHEITSPROTOKOLL", |ui| {
                let hdr = ["", "Eintrag", "Wert", "Rohwert"];
                let spec = [16.0, -3.0, -3.0, 150.0];
                kopfzeile(ui, &spec, &hdr, &[false, false, false, true]);
                for (i, r) in rows.iter().enumerate() {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                    if i % 2 == 1 {
                        ui.painter().rect_filled(rect, 6.0, Color32::from_gray(11));
                    }
                    let c = split_cols(rect.shrink2(vec2(8.0, 0.0)), &spec);
                    if let Some(zs) = r.zustand {
                        ui.painter().circle_filled(c[0].center(), 4.0, zustand_farbe(zs));
                    }
                    cell_text(ui, c[1], &r.name, reg(13.5), Color32::from_gray(200), false);
                    cell_text(ui, c[2], &r.wert, sb(13.5), TEXT, false);
                    cell_text(ui, c[3], &r.roh, reg(12.5), FAINT, true);
                }
            });
        }
        Smart::Ata { attrs, .. } => {
            section(ui, "SMART · ATA-ATTRIBUTE", |ui| {
                let hdr = ["", "ID", "Attribut", "Aktuell", "Schlechtester", "Schwelle", "Rohwert"];
                let spec = [16.0, 30.0, -4.0, 62.0, 92.0, 66.0, 150.0];
                kopfzeile(ui, &spec, &hdr, &[false, false, false, true, true, true, true]);
                for (i, a) in attrs.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                    if i % 2 == 1 {
                        ui.painter().rect_filled(rect, 6.0, Color32::from_gray(11));
                    }
                    let c = split_cols(rect.shrink2(vec2(8.0, 0.0)), &spec);
                    ui.painter().circle_filled(c[0].center(), 4.0, zustand_farbe(a.zustand()));
                    cell_text(ui, c[1], &format!("{:02X}", a.id), reg(12.5), MUTED, false);
                    cell_text(ui, c[2], a.name(), reg(13.5), Color32::from_gray(200), false);
                    cell_text(ui, c[3], &a.aktuell.to_string(), sb(13.5), TEXT, true);
                    cell_text(ui, c[4], &a.schlechtester.to_string(), reg(13.5), MUTED, true);
                    cell_text(ui, c[5], &a.schwelle.map(|s| s.to_string()).unwrap_or("–".into()), reg(13.5), MUTED, true);
                    let roh = match a.id {
                        190 | 194 => format!("{} °C", a.roh[0]),
                        _ => tausender(a.roh_wert() as u128),
                    };
                    cell_text(ui, c[6], &roh, reg(12.5), Color32::from_gray(170), true);
                    resp.on_hover_text(format!(
                        "{}{}\nRohdaten: {}",
                        a.name(),
                        if a.vorausfall() { " (Vorausfall-Attribut: Erreichen der Schwelle kündigt einen Ausfall an)" } else { "" },
                        a.roh.iter().rev().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
                    ));
                }
            });
        }
    }
}

fn kopfzeile(ui: &mut Ui, spec: &[f32], hdr: &[&str], rechts: &[bool]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let c = split_cols(rect.shrink2(vec2(8.0, 0.0)), spec);
    for (i, h) in hdr.iter().enumerate() {
        cell_text(ui, c[i], &h.to_uppercase(), sb(11.0), FAINT, rechts[i]);
    }
    ui.painter().line_segment([pos2(rect.left(), rect.bottom()), pos2(rect.right(), rect.bottom())], Stroke::new(1.0_f32, LINE));
    ui.add_space(4.0);
}

fn part_farbe(p: &geraete::Partition, i: usize) -> Color32 {
    if p.volume.is_some() {
        [ACCENT, GREEN, ORANGE, Color32::from_rgb(0xb3, 0x8b, 0xff), Color32::from_rgb(0xff, 0x7a, 0xb6)][i % 5]
    } else {
        match p.art.as_str() {
            "EFI-System" => Color32::from_gray(110),
            "Wiederherstellung" => Color32::from_gray(80),
            _ => Color32::from_gray(60),
        }
    }
}

fn details(ui: &mut Ui, l: &Laufwerk) {
    if !l.partitionen.is_empty() && l.groesse > 0 {
        section(ui, &format!("PARTITIONEN · {}", l.partitionsstil), |ui| {
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(r, 8.0, Color32::from_gray(16));
            let mut farb_i = 0;
            let farben: Vec<Color32> = l
                .partitionen
                .iter()
                .map(|pt| {
                    let c = part_farbe(pt, farb_i);
                    if pt.volume.is_some() {
                        farb_i += 1;
                    }
                    c
                })
                .collect();
            // Partitionen nacheinander; kleine bekommen eine Mindestbreite, die großen teilen sich den Rest.
            // Nicht zugeordneter Platz bleibt als dunkler Rest am Ende sichtbar.
            let min_w = 10.0;
            let luecke = 3.0;
            let gesamt = l.groesse as f64;
            let n = l.partitionen.len() as f32;
            let belegt_anteil = (l.partitionen.iter().map(|pt| pt.groesse).sum::<u64>() as f64 / gesamt).min(1.0) as f32;
            let nutzbar = (w * belegt_anteil - luecke * (n - 1.0)).max(n * min_w);
            let roh: Vec<f32> = l.partitionen.iter().map(|pt| (pt.groesse as f64 / gesamt) as f32 * w).collect();
            let klein: f32 = roh.iter().filter(|x| **x < min_w).count() as f32 * min_w;
            let gross: f32 = roh.iter().filter(|x| **x >= min_w).sum();
            let faktor = if gross > 0.0 { ((nutzbar - klein) / gross).max(0.0) } else { 0.0 };
            let mut x = r.left();
            for (i, pt) in l.partitionen.iter().enumerate() {
                let bw = if roh[i] < min_w { min_w } else { (roh[i] * faktor).max(min_w) };
                let pr = Rect::from_min_size(pos2(x, r.top()), vec2(bw.min(r.right() - x).max(2.0), r.height()));
                x += bw + luecke;
                p.rect_filled(pr, 6.0, farben[i].gamma_multiply(if pt.volume.is_some() { 0.85 } else { 1.0 }));
                if pr.width() > 70.0 {
                    let label = match pt.volume {
                        Some(b) => format!("{b}:  {}", bytes(pt.groesse as u128)),
                        None => bytes(pt.groesse as u128),
                    };
                    let g = elided(ui.ctx(), &label, sb(12.5), Color32::BLACK, pr.width() - 14.0);
                    p.galley(pos2(pr.left() + 8.0, pr.center().y - g.size().y / 2.0), g, Color32::BLACK);
                }
            }
            ui.add_space(10.0);
            for (i, pt) in l.partitionen.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (q, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(q, 3.0, farben[i]);
                    let mut t = format!("Partition {} · {} · {}", pt.nummer, pt.art, bytes(pt.groesse as u128));
                    if !pt.name.is_empty() {
                        t.push_str(&format!(" · „{}“", pt.name));
                    }
                    ui.label(RichText::new(t).font(reg(13.0)).color(Color32::from_gray(200)));
                    if let Some(v) = pt.volume.and_then(|b| l.volumes.iter().find(|v| v.buchstabe == b)) {
                        ui.label(RichText::new(format!("→ {}: {} {}", v.buchstabe, v.name, v.dateisystem)).font(reg(13.0)).color(MUTED));
                    }
                });
            }
        });
    }

    if !l.volumes.is_empty() {
        section(ui, "VOLUMES", |ui| {
            for v in &l.volumes {
                let w = ui.available_width();
                let (r, _) = ui.allocate_exact_size(vec2(w, 46.0), Sense::hover());
                let p = ui.painter();
                p.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, format!("{}:", v.buchstabe), sb(20.0), TEXT);
                let info = Rect::from_min_max(pos2(r.left() + 44.0, r.top() + 4.0), pos2(r.right(), r.bottom() - 4.0));
                let name = if v.name.is_empty() { "(ohne Namen)".to_string() } else { v.name.clone() };
                p.text(info.left_top(), Align2::LEFT_TOP, format!("{name}  ·  {}", v.dateisystem), reg(13.0), Color32::from_gray(200));
                let belegt = v.gesamt.saturating_sub(v.frei);
                let a = belegt as f32 / v.gesamt.max(1) as f32;
                p.text(
                    info.right_top(),
                    Align2::RIGHT_TOP,
                    format!("{} frei von {}  ·  {} % belegt", bytes(v.frei as u128), bytes(v.gesamt as u128), (a * 100.0).round()),
                    reg(12.5),
                    MUTED,
                );
                let br = Rect::from_min_size(pos2(info.left(), info.bottom() - 7.0), vec2(info.width(), 7.0));
                balken(p, br, a, if a > 0.9 { DANGER } else if a > 0.8 { ORANGE } else { ACCENT });
                ui.add_space(6.0);
            }
        });
    }

    let mut zeilen: Vec<(String, String)> = vec![
        ("Modell".into(), l.modell.clone()),
        ("Hersteller".into(), if l.hersteller.is_empty() { "–".into() } else { l.hersteller.clone() }),
        ("Seriennummer".into(), l.seriennummer.clone()),
        ("Firmware".into(), l.firmware.clone()),
        ("Schnittstelle".into(), l.bus_text().into()),
        (
            "Kapazität".into(),
            if l.kein_medium { "kein Medium".into() } else { format!("{}  ({} GiB, {} Byte)", bytes(l.groesse as u128), komma(l.groesse as f64 / (1u64 << 30) as f64, 1), tausender(l.groesse as u128)) },
        ),
        ("Bauart".into(), match l.ssd { Some(true) => "SSD (keine Suchzeit)".into(), Some(false) => "Festplatte (HDD)".into(), None => "unbekannt".into() }),
    ];
    if let (Some(lo), Some(ph)) = (l.sektor_logisch, l.sektor_physisch) {
        zeilen.push(("Sektorgröße".into(), format!("{lo} Byte logisch · {ph} Byte physisch")));
    }
    if let Some(t) = l.trim {
        zeilen.push(("TRIM".into(), if t { "unterstützt".into() } else { "nein".into() }));
    }
    zeilen.push(("Wechselmedium".into(), if l.wechselmedium { "ja".into() } else { "nein".into() }));
    zeilen.push(("Partitionsstil".into(), l.partitionsstil.into()));
    zeilen.push(("Datenträgernummer".into(), format!("{}  (\\\\.\\PhysicalDrive{})", l.nummer, l.nummer)));
    match &l.smart {
        Smart::Nvme { ident: Some(i), .. } => {
            if let Some(v) = &i.version {
                zeilen.push(("NVMe-Version".into(), v.clone()));
            }
            zeilen.push(("PCI-Hersteller-ID".into(), format!("{:04X}", i.vid)));
            zeilen.push(("Namespaces".into(), i.namespaces.to_string()));
            zeilen.push(("Flüchtiger Schreibcache".into(), if i.schreibcache { "vorhanden".into() } else { "nein".into() }));
            if i.mdts > 0 {
                zeilen.push(("Max. Übertragung je Befehl".into(), format!("{} KiB (bei 4-KiB-Seiten)", 4u64 << i.mdts)));
            }
            if i.kapazitaet > 0 {
                zeilen.push(("NVM-Kapazität".into(), bytes(i.kapazitaet)));
            }
            if !i.energie.is_empty() {
                let t: Vec<String> = i
                    .energie
                    .iter()
                    .enumerate()
                    .map(|(n, e)| format!("PS{n} {} W{}", komma(e.watt as f64, if e.watt < 0.1 { 4 } else { 2 }), if e.nicht_operativ { " (Ruhe)" } else { "" }))
                    .collect();
                zeilen.push(("Energiezustände".into(), t.join(" · ")));
            }
        }
        Smart::Ata { ident: Some(i), .. } => {
            if let Some(d) = i.drehzahl {
                zeilen.push(("Drehzahl".into(), if d == 1 { "keine (SSD)".into() } else { format!("{} U/min", tausender(d as u128)) }));
            }
            if let Some(m) = i.sata_max {
                zeilen.push(("SATA-Geschwindigkeit".into(), format!("aktuell {} · maximal {}", i.sata_aktuell.map(smart::sata_text).unwrap_or("?"), smart::sata_text(m))));
            }
            if i.sektoren > 0 {
                zeilen.push(("Adressierbare Sektoren".into(), tausender(i.sektoren as u128)));
            }
        }
        _ => {}
    }
    let (w, k) = l.temp_grenzen();
    if w.is_some() || k.is_some() {
        zeilen.push((
            "Temperaturgrenzen".into(),
            format!("Warnung {} · kritisch {}", w.map(|v| format!("{v} °C")).unwrap_or("–".into()), k.map(|v| format!("{v} °C")).unwrap_or("–".into())),
        ));
    }
    section(ui, "LAUFWERK", |ui| {
        egui::Grid::new("details").num_columns(2).spacing(vec2(28.0, 9.0)).show(ui, |ui| {
            for (k, v) in &zeilen {
                ui.label(RichText::new(k).font(reg(13.5)).color(MUTED));
                ui.add(egui::Label::new(RichText::new(v).font(reg(13.5)).color(TEXT)).wrap());
                ui.end_row();
            }
        });
    });
}

fn tempo_ergebnisse(ui: &mut Ui, stand: Option<&tempo::Stand>) {
    section(ui, "ERGEBNISSE", |ui| {
        let leer = tempo::Stand::default();
        let s = stand.unwrap_or(&leer);
        let skala = |v: f64| ((v / 1e6).max(1.0).ln() / 20_000f64.ln()) as f32;
        for (i, t) in tempo::TESTS.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t.name).font(sb(14.0)).color(TEXT));
                ui.label(RichText::new(t.info).font(reg(12.0)).color(FAINT));
            });
            for richtung in 0..2 {
                let w = ui.available_width();
                let (r, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
                let p = ui.painter();
                let farbe = if richtung == 0 { ACCENT } else { ORANGE };
                p.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, if richtung == 0 { "Lesen" } else { "Schreiben" }, reg(13.0), MUTED);
                let br = Rect::from_min_max(pos2(r.left() + 84.0, r.center().y - 5.0), pos2(r.right() - 250.0, r.center().y + 5.0));
                let aktiv = s.aktiv == Some((i, richtung));
                let (wert, txt) = match s.ergebnisse[i][richtung] {
                    Some(m) => {
                        let mut t = rate(m.bytes_pro_s);
                        if t.len() < 40 && i > 0 {
                            t.push_str(&format!("  ·  {} IOPS", tausender(m.iops.round() as u128)));
                        }
                        if t.len() < 60 && t.contains("IOPS") && i == 2 {
                            t.push_str(&format!("  ·  {} µs", komma(m.latenz_us, 0)));
                        }
                        (Some(m.bytes_pro_s), t)
                    }
                    None if aktiv => (Some(s.live_bytes_pro_s), format!("{} …", rate(s.live_bytes_pro_s))),
                    None => (None, "–".into()),
                };
                let a = wert.map(skala).unwrap_or(0.0);
                balken(p, br, a, if aktiv { farbe.gamma_multiply(0.6) } else { farbe });
                p.text(pos2(r.right(), r.center().y), Align2::RIGHT_CENTER, txt, if wert.is_some() && !aktiv { sb(13.5) } else { reg(13.5) }, if aktiv { MUTED } else { TEXT });
            }
            ui.add_space(8.0);
        }
        if stand.is_some() {
            ui.add_space(4.0);
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
            let p = ui.painter();
            let br = Rect::from_min_max(pos2(r.left(), r.center().y - 3.0), pos2(r.right() - 260.0, r.center().y + 3.0));
            balken(p, br, s.anteil, if s.fehler.is_some() { DANGER } else { ACCENT });
            let txt = match &s.fehler {
                Some(e) => format!("Fehler: {e}"),
                None if !s.fertig && s.live_bytes_pro_s > 0.0 && s.phase.starts_with("Testdatei") => format!("{} · {}", s.phase, rate(s.live_bytes_pro_s)),
                None => s.phase.clone(),
            };
            let g = elided(ui.ctx(), &txt, reg(12.5), if s.fehler.is_some() { DANGER } else { MUTED }, 250.0);
            p.galley(pos2(r.right() - g.size().x, r.center().y - g.size().y / 2.0), g, MUTED);
            if s.fertig && s.fehler.is_none() && !s.ziel.is_empty() {
                ui.label(RichText::new(format!("Testdatei {} ({}) wurde wieder gelöscht. Skala logarithmisch bis 20.000 MB/s.", s.ziel, bytes(s.groesse as u128))).font(reg(12.0)).color(FAINT));
            }
        } else {
            ui.label(RichText::new("Noch kein Test gelaufen. Balken logarithmisch bis 20.000 MB/s.").font(reg(12.5)).color(FAINT));
        }
    });
}

#[cfg(feature = "screenshot")]
impl App {
    /// LI_AUSWAHL=<Index>, LI_TAB=smart|details|tempo, LI_TEMPO=1 (Testlauf starten)
    fn foto_schritt(&mut self, ctx: &egui::Context) {
        let Some((pfad, n)) = self.foto.clone() else { return };
        if self.laufwerke.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if n == 0 {
            if let Some(i) = std::env::var("LI_AUSWAHL").ok().and_then(|v| v.parse::<usize>().ok()) {
                self.auswahl = self.laufwerke.get(i).map(|l| l.schluessel());
            }
            self.tab = match std::env::var("LI_TAB").as_deref() {
                Ok("details") => Tab::Details,
                Ok("tempo") => Tab::Tempo,
                _ => Tab::Smart,
            };
            // etwas Temperaturverlauf vortäuschen, damit die Grafik etwas zeigt
            let jetzt = self.start.elapsed().as_secs_f64();
            for l in &self.laufwerke {
                if let Some(t) = l.temperatur() {
                    let v = self.verlauf.entry(l.schluessel()).or_default();
                    v.clear();
                    for k in 0..120 {
                        let x = k as f64 * 5.0;
                        let d = ((x / 47.0).sin() * 2.0 + (x / 13.0).cos()).round() as i32;
                        v.push_back((jetzt - VERLAUF_SEK + x, t + d - 1));
                    }
                }
            }
        }
        if n == 1 && std::env::var("LI_TEMPO").is_ok() {
            if let Some(l) = self.laufwerke.iter().find(|l| Some(l.schluessel()) == self.auswahl) {
                let stand = Arc::new(Mutex::new(tempo::Stand::default()));
                let ordner = tempo::testordner(l.volumes.first().map(|v| v.buchstabe).unwrap_or('C'));
                tempo::ausfuehren(&ordner, self.tempo_groesse << 20, Duration::from_secs(1), &AtomicBool::new(false), &stand, &|| {});
                self.tempo = Some(TempoLauf { laufwerk: l.schluessel(), stop: Arc::new(AtomicBool::new(false)), stand });
            }
        }
        let warten = 30;
        if n == warten {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        if n > warten {
            let bild = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None })
            });
            if let Some(img) = bild {
                let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
                foto::png(&pfad, img.size[0], img.size[1], &rgba);
                std::process::exit(0);
            }
        }
        self.foto = Some((pfad, n + 1));
        ctx.request_repaint();
    }
}

// ============================================================================ Abfrage im Hintergrund
fn abfrage_starten(ctx: egui::Context, geteilt: Arc<Mutex<Geteilt>>, neu_lesen: Arc<AtomicBool>, live: Arc<AtomicBool>, admin: bool) {
    std::thread::spawn(move || {
        let mut letzte_hdd: Option<Instant> = None;
        let mut alt: Vec<Laufwerk> = Vec::new();
        loop {
            let erzwungen = neu_lesen.swap(false, Ordering::Relaxed);
            let hdd = erzwungen || letzte_hdd.map_or(true, |t| t.elapsed() > Duration::from_secs(300));
            let mut neu = geraete::erfassen(admin, hdd);
            if hdd {
                letzte_hdd = Some(Instant::now());
            }
            for l in &mut neu {
                if matches!(l.smart, Smart::Ausgelassen) {
                    if let Some(a) = alt.iter().find(|a| a.nummer == l.nummer && a.groesse == l.groesse) {
                        l.smart = a.smart.clone();
                        l.modell = a.modell.clone();
                        l.seriennummer = a.seriennummer.clone();
                        l.firmware = a.firmware.clone();
                        l.hersteller = a.hersteller.clone();
                        l.ssd = a.ssd;
                    }
                }
            }
            alt = neu.clone();
            {
                let mut g = geteilt.lock().unwrap();
                g.laufwerke = Some(neu);
                g.generation += 1;
            }
            ctx.request_repaint();
            let t0 = Instant::now();
            while t0.elapsed() < ABFRAGE || !live.load(Ordering::Relaxed) {
                if neu_lesen.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
}

impl eframe::App for App {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.uebernehmen();
        #[cfg(feature = "screenshot")]
        self.foto_schritt(ctx);
        self.top_bar(ctx);
        self.liste(ctx);
        self.hauptbereich(ctx);
        if let Some((m, t)) = &self.meldung {
            if t.elapsed() > Duration::from_secs(3) {
                self.meldung = None;
            } else {
                let m = m.clone();
                egui::Area::new(egui::Id::new("meldung")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -24.0)).show(ctx, |ui| {
                    Frame::none()
                        .fill(Color32::from_gray(18))
                        .stroke(Stroke::new(1.0_f32, Color32::from_gray(50)))
                        .rounding(10.0)
                        .inner_margin(Margin::symmetric(16.0, 10.0))
                        .show(ui, |ui| ui.label(RichText::new(m).font(reg(14.0)).color(TEXT)));
                });
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        // Anzeige „vor x s gelesen“ aktuell halten
        ctx.request_repaint_after(Duration::from_secs(1));
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(t) = &self.tempo {
            t.stop.store(true, Ordering::Relaxed);
            // dem Test kurz Zeit geben, die Testdatei zu löschen
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(3) && !t.stand.lock().map(|s| s.fertig).unwrap_or(true) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

// ============================================================================ Stil
fn setup_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut sb_family = Vec::new();
    let ordner = std::env::var("LI_FONTS").unwrap_or_else(|_| r"C:\Windows\Fonts".into());
    let schrift = |n: &str| std::fs::read(std::path::Path::new(&ordner).join(n));
    if let Ok(b) = schrift("seguisb.ttf") {
        fonts.font_data.insert("segoe_sb".into(), FontData::from_owned(b));
        sb_family.push("segoe_sb".to_string());
    }
    if let Ok(b) = schrift("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), FontData::from_owned(b));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "segoe".into());
    }
    if let Ok(b) = schrift("seguisym.ttf") {
        fonts.font_data.insert("segoe_sym".into(), FontData::from_owned(b));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().push("segoe_sym".into());
    }
    if let Ok(b) = schrift("seguiemj.ttf") {
        fonts.font_data.insert("segoe_emj".into(), FontData::from_owned(b));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().push("segoe_emj".into());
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
    fill(4, 12, 60, 52, Color32::from_rgb(0x4a, 0x52, 0x60));
    fill(10, 18, 54, 26, ACCENT);
    fill(10, 31, 38, 39, ORANGE);
    fill(46, 42, 52, 48, GREEN);
    egui::IconData { rgba, width: s as u32, height: s as u32 }
}

fn main() -> eframe::Result<()> {
    geraete::fehlerdialoge_aus();
    let args: Vec<String> = std::env::args().collect();
    // Ohne Oberfläche (für Tests und Skripte):
    //   --bericht <datei>                              Bericht aller Laufwerke
    //   --tempotest <Laufwerksbuchstabe> <MiB> <s> <datei>  Tempotest
    if args.len() >= 3 && args[1] == "--bericht" {
        let l = geraete::erfassen(geraete::ist_admin(), true);
        let _ = std::fs::write(&args[2], bericht::text(&l, geraete::ist_admin()));
        return Ok(());
    }
    if args.len() >= 6 && args[1] == "--tempotest" {
        let b = args[2].chars().next().unwrap_or('C');
        let mib: u64 = args[3].parse().unwrap_or(256);
        let sek: u64 = args[4].parse().unwrap_or(3);
        let stand = Arc::new(Mutex::new(tempo::Stand::default()));
        let stop = AtomicBool::new(false);
        tempo::ausfuehren(&tempo::testordner(b), mib << 20, Duration::from_secs(sek), &stop, &stand, &|| {});
        let s = stand.lock().unwrap().clone();
        let mut out = format!("Ziel: {}\nPhase: {}\nFehler: {:?}\n", s.ziel, s.phase, s.fehler);
        for (i, t) in tempo::TESTS.iter().enumerate() {
            for (r, name) in ["Lesen", "Schreiben"].iter().enumerate() {
                if let Some(m) = s.ergebnisse[i][r] {
                    out.push_str(&format!("{:<22} {:<10} {:>14}  {:>12} IOPS  {:>8} µs\n", t.name, name, rate(m.bytes_pro_s), tausender(m.iops as u128), komma(m.latenz_us, 1)));
                }
            }
        }
        let _ = std::fs::write(&args[5], out);
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Laufwerks-Info")
            .with_inner_size([1340.0, std::env::var("LI_HOEHE").ok().and_then(|h| h.parse().ok()).unwrap_or(900.0)])
            .with_min_inner_size([980.0, 620.0])
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native("Laufwerks-Info", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
