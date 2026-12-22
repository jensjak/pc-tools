//! Speicher-Analyse – zeigt als Treemap und Liste, welche Ordner/Dateien viel Platz belegen.
#![windows_subsystem = "windows"]

mod dupes;

use eframe::egui::{
    self, pos2, text::LayoutJob, text::TextFormat, text::TextWrapping, vec2, Align, Align2, Color32,
    FontData, FontDefinitions, FontFamily, FontId, Frame, Galley, Key, Label, Layout, Margin, Mesh,
    Rect, Response, RichText, Sense, Shape, Stroke, Ui,
};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

// ============================================================================ Farben & Konstanten
const NONE: u32 = u32::MAX;
const ACCENT: Color32 = Color32::from_rgb(0x3d, 0xd6, 0xf5);
const DANGER: Color32 = Color32::from_rgb(0xe0, 0x3e, 0x5c);
const TEXT: Color32 = Color32::from_gray(232);
const MUTED: Color32 = Color32::from_gray(140);
const FAINT: Color32 = Color32::from_gray(70);
const LINE: Color32 = Color32::from_gray(26);
const ROW_H: f32 = 28.0;
const TOP_N: usize = 500;
const CAT_OTHER: u8 = 7;
const CAT_DIR: u8 = 8;
const OTHER_COLOR: Color32 = Color32::from_rgb(0x8e, 0x96, 0xa0);
const DIR_COLOR: Color32 = Color32::from_rgb(0x5c, 0x6b, 0x8a);

struct Cat {
    name: &'static str,
    color: Color32,
    exts: &'static [&'static str],
}

const CATS: [Cat; 7] = [
    Cat { name: "Video", color: Color32::from_rgb(0xff, 0x5d, 0x73),
          exts: &["mp4", "mkv", "avi", "mov", "wmv", "m4v", "webm", "flv", "mpg", "mpeg", "ts", "m2ts", "vob"] },
    Cat { name: "Bilder", color: Color32::from_rgb(0xff, 0xa9, 0x4d),
          exts: &["jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "heic", "raw", "cr2", "cr3", "nef", "arw", "dng", "psd", "webp", "svg", "ico"] },
    Cat { name: "Audio", color: Color32::from_rgb(0xff, 0xd4, 0x3b),
          exts: &["mp3", "wav", "flac", "aac", "ogg", "m4a", "wma", "opus", "aiff"] },
    Cat { name: "Archive", color: Color32::from_rgb(0xc7, 0x7d, 0xff),
          exts: &["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "iso", "img", "vhd", "vhdx", "vmdk", "cab", "wim", "esd"] },
    Cat { name: "Programme", color: Color32::from_rgb(0x4d, 0x9d, 0xf7),
          exts: &["exe", "dll", "msi", "sys", "so", "bin", "pak", "dat", "appx", "msix", "ocx", "mui", "cat", "node"] },
    Cat { name: "Dokumente", color: Color32::from_rgb(0x69, 0xdb, 0x7c),
          exts: &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "odt", "ods", "rtf", "csv", "md", "epub", "one", "pst", "ost"] },
    Cat { name: "Code", color: Color32::from_rgb(0x38, 0xd9, 0xa9),
          exts: &["py", "pyc", "js", "ts", "java", "class", "jar", "c", "cpp", "h", "cs", "go", "rs", "json", "xml", "html", "css", "db", "sqlite", "log", "rlib", "pdb", "obj"] },
];

fn cat_color(c: u8) -> Color32 {
    match c {
        0..=6 => CATS[c as usize].color,
        CAT_DIR => DIR_COLOR,
        _ => OTHER_COLOR,
    }
}
fn cat_name(c: u8) -> &'static str {
    match c {
        0..=6 => CATS[c as usize].name,
        CAT_DIR => "Ordner",
        _ => "Sonstige",
    }
}
fn cat_of_ext(ext: &str) -> u8 {
    for (i, c) in CATS.iter().enumerate() {
        if c.exts.contains(&ext) {
            return i as u8;
        }
    }
    CAT_OTHER
}
fn ext_key(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => name[i..].to_ascii_lowercase(),
        _ => "(ohne)".into(),
    }
}
fn cat_of_name(name: &str) -> u8 {
    let e = ext_key(name);
    if e.starts_with('.') { cat_of_ext(&e[1..]) } else { CAT_OTHER }
}

fn shade(c: Color32, f: f32) -> Color32 {
    let m = |v: u8| ((v as f32) * f).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

// ============================================================================ Formatierung
fn fmt_size(n: u64) -> String {
    let mut v = n as f64;
    for u in ["B", "KB", "MB", "GB", "TB"] {
        if v < 1024.0 || u == "TB" {
            return if u == "B" { format!("{n} B") } else { format!("{v:.1} {u}").replace('.', ",") };
        }
        v /= 1024.0;
    }
    unreachable!()
}
fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    out
}
fn fmt_pct(p: f64) -> String {
    format!("{:.1} %", p * 100.0).replace('.', ",")
}

// ============================================================================ Windows-Helfer
#[link(name = "kernel32")]
extern "system" {
    fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
}
fn disk_space(p: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut a, mut t, mut f) = (0u64, 0u64, 0u64);
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut a, &mut t, &mut f) };
    (ok != 0).then_some((t, f))
}

struct DriveInfo {
    root: String,
    total: u64,
    free: u64,
}
fn list_drives() -> Vec<DriveInfo> {
    (b'A'..=b'Z')
        .map(|c| format!("{}:\\", c as char))
        .filter_map(|root| {
            let (total, free) = disk_space(Path::new(&root))?;
            Some(DriveInfo { root, total, free })
        })
        .collect()
}

// ============================================================================ Datenmodell & Scan
struct Node {
    name: Box<str>,
    size: u64,
    files: u64,
    parent: u32,
    children: Vec<u32>,
    is_dir: bool,
    error: bool,
    removed: bool,
    cat: u8,
}

struct ExtStat {
    ext: String,
    size: u64,
    count: u64,
}

struct Data {
    nodes: Vec<Node>,
    root_path: PathBuf,
    ext: Vec<ExtStat>,
    top: Vec<u32>,
    duration: f64,
    errors: u64,
    cancelled: bool,
    disk: Option<(u64, u64)>,
}

impl Data {
    fn node(&self, i: u32) -> &Node {
        &self.nodes[i as usize]
    }
    fn path(&self, i: u32) -> PathBuf {
        let mut parts = Vec::new();
        let mut c = i;
        while self.node(c).parent != NONE {
            parts.push(c);
            c = self.node(c).parent;
        }
        let mut p = self.root_path.clone();
        for &x in parts.iter().rev() {
            p.push(&*self.node(x).name);
        }
        p
    }
    fn chain(&self, i: u32) -> Vec<u32> {
        let mut v = vec![i];
        let mut c = i;
        while self.node(c).parent != NONE {
            c = self.node(c).parent;
            v.push(c);
        }
        v.reverse();
        v
    }
}

#[derive(Default)]
struct Progress {
    files: AtomicU64,
    dirs: AtomicU64,
    bytes: AtomicU64,
    errors: AtomicU64,
    cancel: AtomicBool,
    current: Mutex<String>,
}

struct TmpNode {
    name: Box<str>,
    size: u64,
    files: u64,
    is_dir: bool,
    error: bool,
    children: Vec<TmpNode>,
}

fn scan_dir(path: &Path, name: Box<str>, p: &Progress) -> TmpNode {
    let mut node = TmpNode { name, size: 0, files: 0, is_dir: true, error: false, children: Vec::new() };
    if p.cancel.load(Relaxed) {
        return node;
    }
    p.dirs.fetch_add(1, Relaxed);
    if let Ok(mut c) = p.current.try_lock() {
        c.clear();
        c.push_str(&path.to_string_lossy());
    }
    let rd = match std::fs::read_dir(path) {
        Ok(r) => r,
        Err(_) => {
            node.error = true;
            p.errors.fetch_add(1, Relaxed);
            return node;
        }
    };
    let mut subdirs = Vec::new();
    for e in rd {
        let Ok(e) = e else {
            p.errors.fetch_add(1, Relaxed);
            continue;
        };
        let Ok(ft) = e.file_type() else { continue };
        // Symlinks und Junctions überspringen (verhindert Schleifen und Doppelzählung)
        if ft.is_symlink() {
            continue;
        }
        let fname: Box<str> = e.file_name().to_string_lossy().into();
        if ft.is_dir() {
            subdirs.push((e.path(), fname));
        } else {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            node.size += len;
            node.files += 1;
            p.files.fetch_add(1, Relaxed);
            p.bytes.fetch_add(len, Relaxed);
            node.children.push(TmpNode { name: fname, size: len, files: 1, is_dir: false, error: false, children: Vec::new() });
        }
    }
    let dirs: Vec<TmpNode> = subdirs.into_par_iter().map(|(pth, n)| scan_dir(&pth, n, p)).collect();
    for d in &dirs {
        node.size += d.size;
        node.files += d.files;
    }
    node.children.extend(dirs);
    node
}

fn flatten(t: TmpNode, parent: u32, nodes: &mut Vec<Node>, ext: &mut HashMap<String, (u64, u64)>) -> u32 {
    let idx = nodes.len() as u32;
    let cat = if t.is_dir { CAT_DIR } else { cat_of_name(&t.name) };
    if !t.is_dir {
        let e = ext.entry(ext_key(&t.name)).or_insert((0, 0));
        e.0 += t.size;
        e.1 += 1;
    }
    nodes.push(Node {
        name: t.name, size: t.size, files: t.files, parent, children: Vec::new(),
        is_dir: t.is_dir, error: t.error, removed: false, cat,
    });
    let mut kids = t.children;
    kids.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    let ch: Vec<u32> = kids.into_iter().map(|k| flatten(k, idx, nodes, ext)).collect();
    nodes[idx as usize].children = ch;
    idx
}

struct ScanJob {
    progress: Arc<Progress>,
    rx: mpsc::Receiver<Data>,
    path: PathBuf,
    started: Instant,
}

fn start_scan(path: PathBuf) -> ScanJob {
    let progress = Arc::new(Progress::default());
    let (tx, rx) = mpsc::channel();
    let p2 = progress.clone();
    let path2 = path.clone();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let t0 = Instant::now();
            let pool = rayon::ThreadPoolBuilder::new().stack_size(32 << 20).build().expect("Thread-Pool");
            let name: Box<str> = path2
                .file_name()
                .map(|s| s.to_string_lossy().into())
                .unwrap_or_else(|| path2.to_string_lossy().into());
            let tmp = pool.install(|| scan_dir(&path2, name, &p2));
            let mut nodes = Vec::new();
            let mut ext = HashMap::new();
            flatten(tmp, NONE, &mut nodes, &mut ext);

            let mut files: Vec<u32> = (0..nodes.len() as u32).filter(|&i| !nodes[i as usize].is_dir).collect();
            let cmp = |a: &u32, b: &u32| nodes[*b as usize].size.cmp(&nodes[*a as usize].size);
            if files.len() > TOP_N {
                files.select_nth_unstable_by(TOP_N, cmp);
                files.truncate(TOP_N);
            }
            files.sort_unstable_by(cmp);

            let mut ext: Vec<ExtStat> = ext.into_iter().map(|(ext, (size, count))| ExtStat { ext, size, count }).collect();
            ext.sort_unstable_by(|a, b| b.size.cmp(&a.size));

            let _ = tx.send(Data {
                nodes,
                disk: disk_space(&path2),
                root_path: path2,
                ext,
                top: files,
                duration: t0.elapsed().as_secs_f64(),
                errors: p2.errors.load(Relaxed),
                cancelled: p2.cancel.load(Relaxed),
            });
        })
        .expect("Scan-Thread");
    ScanJob { progress, rx, path, started: Instant::now() }
}

// ============================================================================ Treemap-Layout
fn squarify(values: &[f64], mut x: f64, mut y: f64, mut w: f64, mut h: f64) -> Vec<Rect> {
    let mk = |x: f64, y: f64, w: f64, h: f64| Rect::from_min_size(pos2(x as f32, y as f32), vec2(w as f32, h as f32));
    let mut out = Vec::with_capacity(values.len());
    let n = values.len();
    let mut i = 0;
    while i < n {
        if w <= 0.0 || h <= 0.0 {
            out.extend(std::iter::repeat(mk(x, y, 0.0, 0.0)).take(n - i));
            break;
        }
        let short = w.min(h);
        let s2 = short * short;
        let mx = values[i];
        let mut sum = values[i];
        let mut worst = (s2 * mx / (sum * sum)).max(sum * sum / (s2 * values[i]));
        let mut j = i + 1;
        while j < n {
            let v = values[j];
            let ns = sum + v;
            let nw = (s2 * mx / (ns * ns)).max(ns * ns / (s2 * v));
            if nw > worst {
                break;
            }
            worst = nw;
            sum = ns;
            j += 1;
        }
        if w >= h {
            let rw = sum / h;
            let mut yy = y;
            for k in i..j {
                let rh = values[k] / rw;
                out.push(mk(x, yy, rw, rh));
                yy += rh;
            }
            x += rw;
            w -= rw;
        } else {
            let rh = sum / w;
            let mut xx = x;
            for k in i..j {
                let rw = values[k] / rh;
                out.push(mk(xx, y, rw, rh));
                xx += rw;
            }
            y += rh;
            h -= rh;
        }
        i = j;
    }
    out
}

struct Tile {
    rect: Rect,
    node: u32,
    depth: u8,
    frame: bool,
}

fn layout_children(d: &Data, idx: u32, r: Rect, depth: usize, maxd: usize, out: &mut Vec<Tile>) {
    if r.width() < 2.0 || r.height() < 2.0 {
        return;
    }
    let kids: Vec<u32> = d.node(idx).children.iter().copied().filter(|&k| d.node(k).size > 0).collect();
    if kids.is_empty() {
        return;
    }
    let total: f64 = kids.iter().map(|&k| d.node(k).size as f64).sum();
    let scale = (r.width() as f64 * r.height() as f64) / total;
    let vals: Vec<f64> = kids.iter().map(|&k| d.node(k).size as f64 * scale).collect();
    let rects = squarify(&vals, r.left() as f64, r.top() as f64, r.width() as f64, r.height() as f64);
    for (&k, rr) in kids.iter().zip(rects) {
        if rr.width() < 1.5 || rr.height() < 1.5 {
            if rr.area() < 0.5 {
                break;
            }
            continue;
        }
        let nd = d.node(k);
        if nd.is_dir && !nd.children.is_empty() && depth + 1 < maxd && rr.width() > 36.0 && rr.height() > 36.0 {
            out.push(Tile { rect: rr, node: k, depth: depth as u8, frame: true });
            let inner = Rect::from_min_max(pos2(rr.left() + 3.0, rr.top() + 20.0), pos2(rr.right() - 3.0, rr.bottom() - 3.0));
            layout_children(d, k, inner, depth + 1, maxd, out);
        } else {
            out.push(Tile { rect: rr, node: k, depth: depth as u8, frame: false });
        }
    }
}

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

/// Spalten aufteilen: positive Werte = feste Breite, negative = flexibles Gewicht.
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

fn row_bg(ui: &Ui, rect: Rect, resp: &Response, selected: bool) {
    let p = ui.painter();
    if selected {
        p.rect_filled(rect.shrink2(vec2(2.0, 1.0)), 6.0, Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 34));
        p.rect_filled(Rect::from_min_size(pos2(rect.left() + 2.0, rect.top() + 6.0), vec2(3.0, rect.height() - 12.0)), 2.0, ACCENT);
    } else if resp.hovered() {
        p.rect_filled(rect.shrink2(vec2(2.0, 1.0)), 6.0, Color32::from_gray(16));
    }
}

fn name_cell(ui: &Ui, r: Rect, nd: &Node) {
    let dot = Rect::from_center_size(pos2(r.left() + 5.0, r.center().y), vec2(9.0, 9.0));
    ui.painter().rect_filled(dot, 2.5, cat_color(nd.cat));
    let tr = Rect::from_min_max(pos2(r.left() + 18.0, r.top()), r.max);
    let name = if nd.error { format!("{}  ⚠", nd.name) } else { nd.name.to_string() };
    if nd.is_dir {
        cell_text(ui, tr, &name, sb(13.5), TEXT, false);
    } else {
        cell_text(ui, tr, &name, reg(13.5), Color32::from_gray(200), false);
    }
}

fn bar_cell(ui: &Ui, r: Rect, frac: f64) {
    let bw = (r.width() - 58.0).clamp(20.0, 90.0);
    let bar = Rect::from_min_size(pos2(r.left(), r.center().y - 3.0), vec2(bw, 6.0));
    let p = ui.painter();
    p.rect_filled(bar, 3.0, Color32::from_gray(26));
    let fw = (bw * frac as f32).max(if frac > 0.0 { 2.0 } else { 0.0 });
    p.rect_filled(Rect::from_min_size(bar.min, vec2(fw, 6.0)), 3.0, ACCENT);
    let tr = Rect::from_min_max(pos2(bar.right() + 8.0, r.top()), r.max);
    cell_text(ui, tr, &fmt_pct(frac), reg(12.5), MUTED, false);
}

fn header(ui: &mut Ui, spec: &[f32], labels: &[String], clickable: &[bool]) -> Option<usize> {
    let w = ui.available_width();
    let (hr, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
    let cols = split_cols(hr.shrink2(vec2(10.0, 0.0)), spec);
    let mut clicked = None;
    for (i, c) in cols.iter().enumerate() {
        let right = i > 0 && labels[i].starts_with("Größe") || labels[i].starts_with("Dateien") || labels[i].starts_with("Anzahl");
        let mut color = MUTED;
        if clickable[i] {
            let r = ui.interact(*c, ui.id().with(("hdr", i)), Sense::click());
            if r.hovered() {
                color = TEXT;
            }
            if r.clicked() {
                clicked = Some(i);
            }
        }
        let rr = if i == 0 { Rect::from_min_max(pos2(c.left() + 18.0, c.top()), c.max) } else { *c };
        cell_text(ui, rr, &labels[i], sb(12.0), color, right);
    }
    ui.painter().hline(hr.x_range(), hr.bottom() - 0.5, Stroke::new(1.0_f32, LINE));
    clicked
}

fn tab_button(ui: &mut Ui, selected: bool, label: &str) -> bool {
    let r = ui.add(
        egui::Button::new(RichText::new(label).font(sb(13.5)).color(if selected { TEXT } else { MUTED })).frame(false),
    );
    if selected {
        ui.painter().hline(r.rect.x_range(), r.rect.bottom() + 4.0, Stroke::new(2.0_f32, ACCENT));
    }
    r.clicked()
}

fn primary_button(ui: &mut Ui, text: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(text).font(sb(14.0)).color(Color32::BLACK))
            .fill(ACCENT)
            .rounding(8.0)
            .min_size(vec2(0.0, 32.0)),
    )
    .clicked()
}

// ============================================================================ App
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Content,
    Top,
    Types,
    Dupes,
}

#[derive(Clone, Copy, PartialEq)]
enum Keep {
    Oldest,
    Newest,
    ShortestPath,
}

const MIN_SIZES: [(&str, u64); 5] = [
    ("alle Dateien", 1),
    ("≥ 100 KB", 100 * 1024),
    ("≥ 1 MB", 1 << 20),
    ("≥ 10 MB", 10 << 20),
    ("≥ 100 MB", 100 << 20),
];

fn fmt_time(t: Option<std::time::SystemTime>) -> String {
    match t {
        Some(t) => chrono::DateTime::<chrono::Local>::from(t).format("%d.%m.%Y %H:%M").to_string(),
        None => "–".into(),
    }
}
#[derive(Clone, Copy, PartialEq)]
enum SortCol {
    Name,
    Size,
    Files,
}

enum Action {
    Navigate(u32),
    Reveal(u32),
    Open(u32),
    CopyPath(u32),
    AskDelete(u32),
    Delete(u32),
    Select(u32),
    SelectScroll(u32),
    ShowInParent(u32),
    Up,
    Back,
    ChooseFolder,
    Scan(PathBuf),
    Cancel,
    FindDupes,
    CancelDupes,
    ToggleMark(usize, usize),
    AutoMark,
    ClearMarks,
    AskDeleteMarked,
    DeleteMarked,
}

struct App {
    data: Option<Data>,
    scan: Option<ScanJob>,
    current: u32,
    history: Vec<u32>,
    selected: Option<u32>,
    depth: usize,
    tab: Tab,
    sort_col: SortCol,
    sort_desc: bool,
    drives: Vec<DriveInfo>,
    drive_sel: usize,
    tiles: Vec<Tile>,
    tiles_key: Option<(u32, [i32; 4], usize, u64)>,
    gen: u64,
    list_cache: Vec<u32>,
    list_key: Option<(u32, SortCol, bool, u64)>,
    pending_delete: Option<u32>,
    scroll_to_sel: bool,
    ctx_node: Option<u32>,
    message: Option<(String, Instant)>,
    actions: Vec<Action>,
    dup_job: Option<dupes::DupJob>,
    dup: Option<dupes::DupResult>,
    dup_min: usize,
    dup_keep: Keep,
    dup_confirm: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext, start: Option<PathBuf>) -> Self {
        setup_style(&cc.egui_ctx);
        let mut app = App {
            data: None, scan: None, current: 0, history: Vec::new(), selected: None, depth: 3,
            tab: Tab::Content, sort_col: SortCol::Size, sort_desc: true, drives: list_drives(), drive_sel: 0,
            tiles: Vec::new(), tiles_key: None, gen: 0, list_cache: Vec::new(), list_key: None,
            pending_delete: None, scroll_to_sel: false, ctx_node: None, message: None, actions: Vec::new(),
            dup_job: None, dup: None, dup_min: 2, dup_keep: Keep::Oldest, dup_confirm: false,
        };
        if let Some(p) = start {
            app.start(p);
        }
        app
    }

    fn start(&mut self, p: PathBuf) {
        if self.scan.is_none() && p.is_dir() {
            self.scan = Some(start_scan(p));
        }
    }

    fn flash(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), Instant::now()));
    }

    fn navigate(&mut self, i: u32) {
        let Some(d) = &self.data else { return };
        if !d.node(i).is_dir || d.node(i).removed || i == self.current {
            return;
        }
        self.history.push(self.current);
        self.current = i;
        self.selected = None;
    }

    fn poll_scan(&mut self, ctx: &egui::Context) {
        let res = self.scan.as_ref().map(|j| j.rx.try_recv());
        match res {
            Some(Ok(data)) => {
                self.data = Some(data);
                self.scan = None;
                self.current = 0;
                self.history.clear();
                self.selected = None;
                self.gen += 1;
                self.tab = Tab::Content;
                self.drives = list_drives();
                if let Some(j) = self.dup_job.take() {
                    j.progress.cancel.store(true, Relaxed);
                }
                self.dup = None;
            }
            Some(Err(mpsc::TryRecvError::Empty)) => ctx.request_repaint_after(Duration::from_millis(100)),
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.scan = None;
                self.flash("Scan fehlgeschlagen.");
            }
            None => {}
        }
        let res = self.dup_job.as_ref().map(|j| j.rx.try_recv());
        match res {
            Some(Ok(r)) => {
                self.dup_job = None;
                let msg = if r.cancelled {
                    "Duplikat-Suche abgebrochen – Ergebnis unvollständig.".to_string()
                } else {
                    format!("Duplikat-Suche fertig in {} s.", format!("{:.1}", r.duration).replace('.', ","))
                };
                self.dup = Some(r);
                self.flash(msg);
            }
            Some(Err(mpsc::TryRecvError::Empty)) => ctx.request_repaint_after(Duration::from_millis(100)),
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.dup_job = None;
                self.flash("Duplikat-Suche fehlgeschlagen.");
            }
            None => {}
        }
    }

    fn start_dupes(&mut self) {
        let Some(d) = &self.data else { return };
        if self.dup_job.is_some() {
            return;
        }
        let min = MIN_SIZES[self.dup_min].1;
        let mut count: HashMap<u64, u32> = HashMap::new();
        for n in d.nodes.iter().filter(|n| !n.is_dir && !n.removed && n.size >= min) {
            *count.entry(n.size).or_default() += 1;
        }
        let cands: Vec<dupes::Candidate> = (0..d.nodes.len() as u32)
            .filter(|&i| {
                let n = d.node(i);
                !n.is_dir && !n.removed && n.size >= min && count.get(&n.size).copied().unwrap_or(0) > 1
            })
            .map(|i| dupes::Candidate { node: i, path: d.path(i), size: d.node(i).size })
            .collect();
        self.dup = None;
        self.dup_job = Some(dupes::start(cands, min));
    }

    fn auto_mark(&mut self) {
        let (Some(dup), Some(d)) = (self.dup.as_mut(), self.data.as_ref()) else { return };
        for g in &mut dup.groups {
            let keep = match self.dup_keep {
                Keep::Oldest => (0..g.files.len()).min_by_key(|&i| g.files[i].mtime),
                Keep::Newest => (0..g.files.len()).max_by_key(|&i| g.files[i].mtime),
                Keep::ShortestPath => (0..g.files.len()).min_by_key(|&i| d.path(g.files[i].node).as_os_str().len()),
            }
            .unwrap_or(0);
            for (i, f) in g.files.iter_mut().enumerate() {
                f.marked = i != keep;
            }
        }
    }

    fn marked_stats(&self) -> (usize, u64) {
        self.dup
            .as_ref()
            .map(|dup| {
                dup.groups.iter().fold((0, 0), |(n, s), g| {
                    let k = g.files.iter().filter(|f| f.marked).count();
                    (n + k, s + k as u64 * g.size)
                })
            })
            .unwrap_or((0, 0))
    }

    fn delete_marked(&mut self) {
        let Some(dup) = &self.dup else { return };
        let mut todo = Vec::new();
        for g in &dup.groups {
            if g.files.iter().all(|f| f.marked) {
                continue; // Sicherheitsnetz: nie alle Exemplare löschen
            }
            todo.extend(g.files.iter().filter(|f| f.marked).map(|f| f.node));
        }
        let (mut ok, mut failed, mut freed) = (0, 0, 0u64);
        for idx in todo {
            let Some(path) = self.data.as_ref().map(|d| d.path(idx)) else { continue };
            match trash::delete(&path) {
                Ok(()) => {
                    freed += self.data.as_ref().map(|d| d.node(idx).size).unwrap_or(0);
                    self.remove_node(idx);
                    ok += 1;
                }
                Err(_) => failed += 1,
            }
        }
        let mut msg = format!("{ok} Duplikate in den Papierkorb verschoben ({} freigegeben)", fmt_size(freed));
        if failed > 0 {
            msg += &format!(", {failed} fehlgeschlagen");
        }
        self.flash(msg);
    }

    fn prune_dupes(&mut self) {
        let (Some(dup), Some(d)) = (self.dup.as_mut(), self.data.as_ref()) else { return };
        for g in &mut dup.groups {
            g.files.retain(|f| !d.node(f.node).removed);
        }
        dup.groups.retain(|g| g.files.len() > 1);
    }

    fn apply_actions(&mut self, ctx: &egui::Context) {
        for a in std::mem::take(&mut self.actions) {
            match a {
                Action::Navigate(i) => self.navigate(i),
                Action::Select(i) => self.selected = Some(i),
                Action::SelectScroll(i) => {
                    self.selected = Some(i);
                    self.scroll_to_sel = true;
                    self.tab = Tab::Content;
                }
                Action::ShowInParent(i) => {
                    let p = self.data.as_ref().map(|d| d.node(i).parent).unwrap_or(NONE);
                    if p != NONE {
                        if p != self.current {
                            self.navigate(p);
                        }
                        self.selected = Some(i);
                        self.scroll_to_sel = true;
                        self.tab = Tab::Content;
                    }
                }
                Action::Up => {
                    let p = self.data.as_ref().map(|d| d.node(self.current).parent).unwrap_or(NONE);
                    if p != NONE {
                        let old = self.current;
                        self.navigate(p);
                        self.selected = Some(old);
                        self.scroll_to_sel = true;
                    }
                }
                Action::Back => {
                    if let Some(h) = self.history.pop() {
                        let old = self.current;
                        self.current = h;
                        self.selected = Some(old);
                        self.scroll_to_sel = true;
                    }
                }
                Action::Open(i) | Action::Reveal(i) | Action::CopyPath(i) => {
                    let Some(path) = self.data.as_ref().map(|d| d.path(i)) else { continue };
                    match a {
                        Action::Open(_) => {
                            let _ = std::process::Command::new("explorer").arg(&path).spawn();
                        }
                        Action::Reveal(_) => {
                            use std::os::windows::process::CommandExt;
                            let _ = std::process::Command::new("explorer")
                                .raw_arg(format!("/select,\"{}\"", path.display()))
                                .spawn();
                        }
                        _ => {
                            ctx.output_mut(|o| o.copied_text = path.display().to_string());
                            self.flash(format!("Pfad kopiert: {}", path.display()));
                        }
                    }
                }
                Action::AskDelete(i) => {
                    if i == 0 {
                        self.flash("Der gescannte Hauptordner kann hier nicht gelöscht werden.");
                    } else {
                        self.pending_delete = Some(i);
                    }
                }
                Action::Delete(i) => self.do_delete(i),
                Action::ChooseFolder => {
                    if let Some(p) = rfd::FileDialog::new().set_title("Ordner zum Analysieren wählen").pick_folder() {
                        self.start(p);
                    }
                }
                Action::Scan(p) => self.start(p),
                Action::FindDupes => self.start_dupes(),
                Action::CancelDupes => {
                    if let Some(j) = &self.dup_job {
                        j.progress.cancel.store(true, Relaxed);
                    }
                }
                Action::ToggleMark(g, f) => {
                    let mut refused = false;
                    if let Some(grp) = self.dup.as_mut().and_then(|d| d.groups.get_mut(g)) {
                        let others_marked = grp.files.iter().enumerate().all(|(i, x)| i == f || x.marked);
                        if !grp.files[f].marked && others_marked {
                            refused = true;
                        } else {
                            grp.files[f].marked = !grp.files[f].marked;
                        }
                    }
                    if refused {
                        self.flash("Mindestens ein Exemplar pro Gruppe bleibt immer erhalten.");
                    }
                }
                Action::AutoMark => self.auto_mark(),
                Action::ClearMarks => {
                    if let Some(dup) = self.dup.as_mut() {
                        dup.groups.iter_mut().flat_map(|g| g.files.iter_mut()).for_each(|f| f.marked = false);
                    }
                }
                Action::AskDeleteMarked => {
                    if self.marked_stats().0 > 0 {
                        self.dup_confirm = true;
                    }
                }
                Action::DeleteMarked => self.delete_marked(),
                Action::Cancel => {
                    if let Some(j) = &self.scan {
                        j.progress.cancel.store(true, Relaxed);
                    }
                }
            }
        }
    }

    fn do_delete(&mut self, idx: u32) {
        let Some(d) = self.data.as_mut() else { return };
        let path = d.path(idx);
        if let Err(e) = trash::delete(&path) {
            self.flash(format!("Fehler beim Verschieben in den Papierkorb: {e}"));
            return;
        }
        let size = d.node(idx).size;
        self.remove_node(idx);
        self.flash(format!("In den Papierkorb verschoben: {}  ({} freigegeben)", path.display(), fmt_size(size)));
    }

    /// Entfernt einen (bereits gelöschten) Knoten aus dem Baum und passt alle Summen an.
    fn remove_node(&mut self, idx: u32) {
        let Some(d) = self.data.as_mut() else { return };
        let (size, files, parent) = { let n = d.node(idx); (n.size, n.files, n.parent) };
        d.nodes[parent as usize].children.retain(|&c| c != idx);
        let mut p = parent;
        while p != NONE {
            let n = &mut d.nodes[p as usize];
            n.size -= size.min(n.size);
            n.files -= files.min(n.files);
            p = n.parent;
        }
        let mut stack = vec![idx];
        while let Some(i) = stack.pop() {
            let n = &mut d.nodes[i as usize];
            n.removed = true;
            if n.is_dir {
                stack.extend(n.children.iter().copied());
            } else {
                let key = ext_key(&n.name);
                let sz = n.size;
                if let Some(e) = d.ext.iter_mut().find(|e| e.ext == key) {
                    e.size -= sz.min(e.size);
                    e.count = e.count.saturating_sub(1);
                }
            }
        }
        d.top.retain(|&i| !d.nodes[i as usize].removed);
        if d.node(self.current).removed {
            self.current = parent;
        }
        self.history.retain(|&h| !d.nodes[h as usize].removed);
        self.selected = None;
        self.gen += 1;
        self.prune_dupes();
    }

    // ------------------------------------------------------------------ Panels
    fn top_bar(&mut self, ctx: &egui::Context) {
        let mut acts = Vec::new();
        egui::TopBottomPanel::top("top")
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 14.0, right: 14.0, top: 10.0, bottom: 8.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                // Feste Zeilenhoehe: alle Elemente werden in derselben Hoehe mittig ausgerichtet
                // (ui.horizontal zentriert nur an der bis dahin erreichten Hoehe, spaetere hoehere Elemente rutschen sonst nach unten).
                const ZEILE: f32 = 32.0;
                let breite = ui.available_width();
                ui.allocate_ui_with_layout(vec2(breite, ZEILE), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_height(ZEILE);
                    ui.spacing_mut().interact_size.y = 30.0; // gleiche Mindesthoehe fuer alle Knoepfe
                    let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(Rect::from_min_size(r.min, vec2(9.0, 18.0)), 2.0, ACCENT);
                    p.rect_filled(Rect::from_min_size(r.min + vec2(10.0, 0.0), vec2(8.0, 9.0)), 2.0, CATS[0].color);
                    p.rect_filled(Rect::from_min_size(r.min + vec2(10.0, 10.0), vec2(8.0, 8.0)), 2.0, CATS[2].color);
                    ui.label(RichText::new("Speicher-Analyse").font(sb(16.0)).color(TEXT));
                    ui.add_space(18.0);
                    let scanning = self.scan.is_some();
                    ui.add_enabled_ui(!scanning, |ui| {
                        if ui.button("Ordner wählen …").clicked() {
                            acts.push(Action::ChooseFolder);
                        }
                        if !self.drives.is_empty() {
                            // Menueknopf statt ComboBox: gleiche Hoehe und gleicher Stil wie die anderen Knoepfe
                            let aktuell = self.drives[self.drive_sel.min(self.drives.len() - 1)].root.clone();
                            ui.menu_button(format!("{aktuell}  ▾"), |ui| {
                                for (i, d) in self.drives.iter().enumerate() {
                                    if ui.selectable_label(self.drive_sel == i, format!("{}   {} frei", d.root, fmt_size(d.free))).clicked() {
                                        self.drive_sel = i;
                                        ui.close_menu();
                                    }
                                }
                            });
                            if ui.button("Laufwerk scannen").clicked() {
                                acts.push(Action::Scan(PathBuf::from(&self.drives[self.drive_sel].root)));
                            }
                        }
                    });
                    if scanning && ui.button("Abbrechen").clicked() {
                        acts.push(Action::Cancel);
                    }
                    if let Some(d) = &self.data {
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(4.0);
                        if ui.add_enabled(!self.history.is_empty(), egui::Button::new("← Zurück")).clicked() {
                            acts.push(Action::Back);
                        }
                        if ui.add_enabled(d.node(self.current).parent != NONE, egui::Button::new("↑ Nach oben")).clicked() {
                            acts.push(Action::Up);
                        }
                        if ui.button("⟳ Neu scannen").on_hover_text("F5").clicked() {
                            acts.push(Action::Scan(d.root_path.clone()));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.set_min_height(ZEILE);
                            // Reihenfolge von rechts: Regler, Wert, Beschriftung -> "Treemap-Tiefe  3  ━━○"
                            ui.add(egui::Slider::new(&mut self.depth, 1..=6).show_value(false));
                            ui.label(RichText::new(self.depth.to_string()).font(sb(14.0)).color(TEXT));
                            ui.label(RichText::new("Treemap-Tiefe").color(MUTED));
                        });
                    }
                });
                if let (Some(d), None) = (&self.data, &self.scan) {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let chain = d.chain(self.current);
                        for (k, &i) in chain.iter().enumerate() {
                            let last = k + 1 == chain.len();
                            let label = if k == 0 { d.root_path.display().to_string() } else { d.node(i).name.to_string() };
                            let txt = RichText::new(label).font(if last { sb(13.5) } else { reg(13.5) }).color(if last { TEXT } else { MUTED });
                            if ui.add(egui::Button::new(txt).frame(false)).clicked() {
                                acts.push(Action::Navigate(i));
                            }
                            if !last {
                                ui.label(RichText::new("›").color(FAINT));
                            }
                        }
                        let n = d.node(self.current);
                        ui.add_space(10.0);
                        ui.label(RichText::new(format!("{}  ·  {} Dateien", fmt_size(n.size), fmt_int(n.files))).color(ACCENT));
                    });
                }
            });
        self.actions.extend(acts);
    }

    fn status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status")
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin::symmetric(14.0, 7.0)))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut items: Vec<(&str, Color32)> = CATS.iter().map(|c| (c.name, c.color)).collect();
                        items.push(("Sonstige", OTHER_COLOR));
                        items.push(("Ordner", DIR_COLOR));
                        for (name, color) in items.iter().rev() {
                            ui.label(RichText::new(*name).size(12.0).color(MUTED));
                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                            ui.painter().rect_filled(r, 2.5, *color);
                            ui.add_space(6.0);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let msg = match &self.message {
                                Some((m, t)) if t.elapsed() < Duration::from_secs(5) => {
                                    ctx.request_repaint_after(Duration::from_millis(500));
                                    RichText::new(m.clone()).color(ACCENT)
                                }
                                _ => match &self.data {
                                    Some(d) => {
                                        let r = d.node(0);
                                        let dur = format!("{:.1}", d.duration).replace('.', ",");
                                        let mut s = format!("{} Dateien  ·  {}  ·  gescannt in {} s", fmt_int(r.files), fmt_size(r.size), dur);
                                        if d.errors > 0 {
                                            s += &format!("  ·  {} ohne Zugriff", fmt_int(d.errors));
                                        }
                                        if let Some((t, f)) = d.disk {
                                            s += &format!("  ·  Laufwerk: {} frei von {}", fmt_size(f), fmt_size(t));
                                        }
                                        if d.cancelled {
                                            s += "  ·  ABGEBROCHEN (unvollständig)";
                                        }
                                        RichText::new(s).color(MUTED)
                                    }
                                    None => RichText::new("Bereit.").color(MUTED),
                                },
                            };
                            ui.add(Label::new(msg.size(12.5)).truncate());
                        });
                    });
                });
            });
    }

    fn side_panel(&mut self, ctx: &egui::Context) {
        let mut acts = Vec::new();
        egui::SidePanel::right("liste")
            .resizable(true)
            .default_width(560.0)
            .min_width(380.0)
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 12.0, right: 12.0, top: 6.0, bottom: 6.0 }))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    for (t, label) in [(Tab::Content, "Inhalt"), (Tab::Top, "Größte Dateien"), (Tab::Types, "Dateitypen"), (Tab::Dupes, "Duplikate")] {
                        if tab_button(ui, self.tab == t, label) {
                            self.tab = t;
                        }
                    }
                });
                ui.add_space(10.0);
                match self.tab {
                    Tab::Content => self.content_list(ui, &mut acts),
                    Tab::Top => self.top_list(ui, &mut acts),
                    Tab::Types => self.types_list(ui),
                    Tab::Dupes => self.dupes_list(ui, &mut acts),
                }
            });
        self.actions.extend(acts);
    }

    fn content_list(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(data) = self.data.as_ref() else { return };
        let key = (self.current, self.sort_col, self.sort_desc, self.gen);
        if self.list_key != Some(key) {
            let mut v = data.node(self.current).children.clone();
            match self.sort_col {
                SortCol::Name => v.sort_by_cached_key(|&i| data.node(i).name.to_lowercase()),
                SortCol::Size => v.sort_by_key(|&i| data.node(i).size),
                SortCol::Files => v.sort_by_key(|&i| (data.node(i).files, data.node(i).size)),
            }
            if self.sort_desc {
                v.reverse();
            }
            self.list_cache = v;
            self.list_key = Some(key);
        }
        let spec = [-1.0, 76.0, 140.0, 62.0];
        let arrow = |c: SortCol| if self.sort_col == c { if self.sort_desc { " ↓" } else { " ↑" } } else { "" };
        let labels = [
            format!("Name{}", arrow(SortCol::Name)),
            format!("Größe{}", arrow(SortCol::Size)),
            "Anteil".to_string(),
            format!("Dateien{}", arrow(SortCol::Files)),
        ];
        if let Some(c) = header(ui, &spec, &labels, &[true, true, false, true]) {
            let sc = [SortCol::Name, SortCol::Size, SortCol::Size, SortCol::Files][c];
            if sc == self.sort_col {
                self.sort_desc = !self.sort_desc;
            } else {
                self.sort_col = sc;
                self.sort_desc = sc != SortCol::Name;
            }
        }
        let list = &self.list_cache;
        let total = data.node(self.current).size.max(1) as f64;
        let mut sa = egui::ScrollArea::vertical().id_salt("content").auto_shrink([false, false]);
        if self.scroll_to_sel {
            if let Some(pos) = self.selected.and_then(|s| list.iter().position(|&x| x == s)) {
                sa = sa.vertical_scroll_offset((pos as f32 * ROW_H - 4.0 * ROW_H).max(0.0));
            }
            self.scroll_to_sel = false;
        }
        let selected = self.selected;
        ui.spacing_mut().item_spacing.y = 0.0;
        sa.show_rows(ui, ROW_H, list.len(), |ui, range| {
            for i in range {
                let idx = list[i];
                let nd = data.node(idx);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                row_bg(ui, rect, &resp, selected == Some(idx));
                let cols = split_cols(rect.shrink2(vec2(10.0, 0.0)), &spec);
                name_cell(ui, cols[0], nd);
                cell_text(ui, cols[1], &fmt_size(nd.size), reg(13.0), TEXT, true);
                bar_cell(ui, cols[2], nd.size as f64 / total);
                if nd.is_dir {
                    cell_text(ui, cols[3], &fmt_int(nd.files), reg(13.0), MUTED, true);
                }
                if resp.double_clicked() {
                    acts.push(if nd.is_dir { Action::Navigate(idx) } else { Action::Open(idx) });
                } else if resp.clicked() || resp.secondary_clicked() {
                    acts.push(Action::Select(idx));
                }
                resp.context_menu(|ui| node_menu(ui, nd, idx, acts));
            }
        });
    }

    fn top_list(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(data) = self.data.as_ref() else { return };
        let spec = [-1.0, 76.0, -1.2];
        header(ui, &spec, &["Datei".into(), "Größe".into(), "Ordner".into()], &[false; 3]);
        let selected = self.selected;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("top").auto_shrink([false, false]).show_rows(ui, ROW_H, data.top.len(), |ui, range| {
            for i in range {
                let idx = data.top[i];
                let nd = data.node(idx);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                row_bg(ui, rect, &resp, selected == Some(idx));
                let cols = split_cols(rect.shrink2(vec2(10.0, 0.0)), &spec);
                name_cell(ui, cols[0], nd);
                cell_text(ui, cols[1], &fmt_size(nd.size), reg(13.0), TEXT, true);
                let folder = data.path(nd.parent).display().to_string();
                cell_text(ui, cols[2], &folder, reg(12.5), MUTED, false);
                if resp.double_clicked() {
                    acts.push(Action::ShowInParent(idx));
                }
                let resp = resp.on_hover_text("Doppelklick: im Ordner anzeigen");
                resp.context_menu(|ui| {
                    if ui.button("Im Ordner anzeigen (Treemap)").clicked() {
                        acts.push(Action::ShowInParent(idx));
                        ui.close_menu();
                    }
                    node_menu(ui, nd, idx, acts);
                });
            }
        });
    }

    fn types_list(&mut self, ui: &mut Ui) {
        let Some(data) = self.data.as_ref() else { return };
        let spec = [-1.0, 92.0, 76.0, 140.0, 64.0];
        header(ui, &spec, &["Endung".into(), "Kategorie".into(), "Größe".into(), "Anteil".into(), "Anzahl".into()], &[false; 5]);
        let total = data.ext.iter().map(|e| e.size).sum::<u64>().max(1) as f64;
        let rows: Vec<&ExtStat> = data.ext.iter().filter(|e| e.count > 0).collect();
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("types").auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for i in range {
                let e = rows[i];
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                row_bg(ui, rect, &resp, false);
                let cols = split_cols(rect.shrink2(vec2(10.0, 0.0)), &spec);
                let cat = if e.ext.starts_with('.') { cat_of_ext(&e.ext[1..]) } else { CAT_OTHER };
                let dot = Rect::from_center_size(pos2(cols[0].left() + 5.0, cols[0].center().y), vec2(9.0, 9.0));
                ui.painter().rect_filled(dot, 2.5, cat_color(cat));
                cell_text(ui, Rect::from_min_max(pos2(cols[0].left() + 18.0, cols[0].top()), cols[0].max), &e.ext, sb(13.5), TEXT, false);
                cell_text(ui, cols[1], cat_name(cat), reg(13.0), MUTED, false);
                cell_text(ui, cols[2], &fmt_size(e.size), reg(13.0), TEXT, true);
                bar_cell(ui, cols[3], e.size as f64 / total);
                cell_text(ui, cols[4], &fmt_int(e.count), reg(13.0), MUTED, true);
            }
        });
    }

    fn dupes_list(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(data) = self.data.as_ref() else { return };

        // Laufende Suche
        if let Some(job) = &self.dup_job {
            let p = &job.progress;
            let (stage, df, tf, db, tb) = (
                p.stage.load(Relaxed),
                p.done_files.load(Relaxed),
                p.total_files.load(Relaxed),
                p.done_bytes.load(Relaxed),
                p.total_bytes.load(Relaxed),
            );
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(30.0).color(ACCENT));
                ui.add_space(12.0);
                let (title, frac, detail) = match stage {
                    3 => (
                        "Vergleiche Inhalte (Stufe 3/3)",
                        if tb > 0 { db as f32 / tb as f32 } else { 0.0 },
                        format!("{} / {} Dateien  ·  {} / {}", fmt_int(df), fmt_int(tf), fmt_size(db), fmt_size(tb)),
                    ),
                    2 => (
                        "Prüfe Dateianfänge (Stufe 2/3)",
                        if tf > 0 { df as f32 / tf as f32 } else { 0.0 },
                        format!("{} / {} Dateien", fmt_int(df), fmt_int(tf)),
                    ),
                    _ => ("Gruppiere nach Größe (Stufe 1/3)", 0.0, String::new()),
                };
                ui.label(RichText::new(title).font(sb(15.0)).color(TEXT));
                ui.add_space(10.0);
                ui.add(egui::ProgressBar::new(frac).desired_width(320.0).fill(ACCENT));
                ui.add_space(6.0);
                ui.label(RichText::new(detail).size(12.5).color(MUTED));
                ui.add_space(14.0);
                if ui.button("Abbrechen").clicked() {
                    acts.push(Action::CancelDupes);
                }
            });
            return;
        }

        // Steuerleiste
        ui.horizontal(|ui| {
            ui.label(RichText::new("Dateigröße").color(MUTED));
            egui::ComboBox::from_id_salt("dupmin").width(110.0).selected_text(MIN_SIZES[self.dup_min].0).show_ui(ui, |ui| {
                for (i, (label, _)) in MIN_SIZES.iter().enumerate() {
                    ui.selectable_value(&mut self.dup_min, i, *label);
                }
            });
            let label = if self.dup.is_some() { "Erneut suchen" } else { "Duplikate suchen" };
            if primary_button(ui, &format!("  {label}  ")) {
                acts.push(Action::FindDupes);
            }
        });

        let Some(dup) = &self.dup else {
            ui.add_space(24.0);
            ui.label(RichText::new("Findet Dateien mit exakt gleichem Inhalt – unabhängig vom Namen.").color(TEXT));
            ui.add_space(4.0);
            ui.label(
                RichText::new("Verglichen wird in drei Stufen: Größe, Dateianfang/-ende und zum Schluss der komplette Inhalt (BLAKE3-Hash). Hardlinks werden erkannt und nicht als Duplikat gezählt. Durchsucht wird der aktuell gescannte Ordner.")
                    .size(12.5)
                    .color(MUTED),
            );
            return;
        };

        let wasted: u64 = dup.groups.iter().map(|g| g.wasted()).sum();
        let nfiles: usize = dup.groups.iter().map(|g| g.files.len()).sum();
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(fmt_size(wasted)).font(sb(18.0)).color(ACCENT));
            ui.label(RichText::new(format!(
                "belegt durch Duplikate  ·  {} Gruppen  ·  {} Dateien",
                fmt_int(dup.groups.len() as u64),
                fmt_int(nfiles as u64)
            )).color(MUTED));
        });
        let mut notes = Vec::new();
        if dup.hardlinks > 0 {
            notes.push(format!("{} Hardlinks ignoriert", fmt_int(dup.hardlinks)));
        }
        if dup.errors > 0 {
            notes.push(format!("{} Dateien nicht lesbar", fmt_int(dup.errors)));
        }
        if dup.min_size > 1 {
            notes.push(format!("nur Dateien ab {}", fmt_size(dup.min_size)));
        }
        if dup.cancelled {
            notes.push("abgebrochen – unvollständig".into());
        }
        if !notes.is_empty() {
            ui.label(RichText::new(notes.join("  ·  ")).size(12.0).color(FAINT));
        }
        if dup.groups.is_empty() {
            ui.add_space(20.0);
            ui.label(RichText::new("Keine Duplikate gefunden.").size(15.0).color(TEXT));
            return;
        }

        let (n_marked, s_marked) = self.marked_stats();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Behalten:").color(MUTED));
            egui::ComboBox::from_id_salt("keep")
                .width(120.0)
                .selected_text(match self.dup_keep {
                    Keep::Oldest => "älteste Datei",
                    Keep::Newest => "neueste Datei",
                    Keep::ShortestPath => "kürzester Pfad",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.dup_keep, Keep::Oldest, "älteste Datei");
                    ui.selectable_value(&mut self.dup_keep, Keep::Newest, "neueste Datei");
                    ui.selectable_value(&mut self.dup_keep, Keep::ShortestPath, "kürzester Pfad");
                });
            if ui.button("Rest markieren").on_hover_text("Markiert in jeder Gruppe alle Dateien außer der zu behaltenden").clicked() {
                acts.push(Action::AutoMark);
            }
            if ui.add_enabled(n_marked > 0, egui::Button::new("Markierung aufheben")).clicked() {
                acts.push(Action::ClearMarks);
            }
        });
        ui.add_space(4.0);
        let del = egui::Button::new(
            RichText::new(format!("{} markierte Dateien in den Papierkorb  ·  {}", fmt_int(n_marked as u64), fmt_size(s_marked)))
                .font(sb(13.5))
                .color(if n_marked > 0 { Color32::WHITE } else { MUTED }),
        )
        .fill(if n_marked > 0 { DANGER } else { Color32::from_gray(20) })
        .rounding(8.0)
        .min_size(vec2(ui.available_width(), 30.0));
        if ui.add_enabled(n_marked > 0, del).clicked() {
            acts.push(Action::AskDeleteMarked);
        }
        ui.add_space(8.0);

        // Zeilen: Gruppenkopf + Dateien
        let mut rows: Vec<(usize, Option<usize>)> = Vec::with_capacity(nfiles + dup.groups.len());
        for (gi, g) in dup.groups.iter().enumerate() {
            rows.push((gi, None));
            rows.extend((0..g.files.len()).map(|fi| (gi, Some(fi))));
        }
        let selected = self.selected;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("dupes").auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for i in range {
                let (gi, fi) = rows[i];
                let g = &dup.groups[gi];
                match fi {
                    None => {
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                        let r = Rect::from_min_max(pos2(rect.left(), rect.top() + 5.0), rect.max);
                        ui.painter().rect_filled(r, egui::Rounding { nw: 6.0, ne: 6.0, sw: 0.0, se: 0.0 }, Color32::from_gray(14));
                        let cols = split_cols(r.shrink2(vec2(10.0, 0.0)), &[-1.0, 170.0]);
                        cell_text(ui, cols[0], &format!("{} ×  {}", g.files.len(), fmt_size(g.size)), sb(13.0), TEXT, false);
                        cell_text(ui, cols[1], &format!("{} verschwendet", fmt_size(g.wasted())), reg(12.5), ACCENT, true);
                    }
                    Some(fi) => {
                        let f = &g.files[fi];
                        let nd = data.node(f.node);
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(5));
                        row_bg(ui, rect, &resp, selected == Some(f.node));
                        let cols = split_cols(rect.shrink2(vec2(10.0, 0.0)), &[18.0, -1.0, -1.3, 112.0]);
                        // Checkbox
                        let cb = Rect::from_center_size(cols[0].center(), vec2(15.0, 15.0));
                        let cb_resp = ui.interact(cb.expand(4.0), ui.id().with(("cb", gi, fi)), Sense::click());
                        let stroke = if cb_resp.hovered() { DANGER } else { Color32::from_gray(80) };
                        if f.marked {
                            ui.painter().rect_filled(cb, 3.0, DANGER);
                            ui.painter().text(cb.center(), Align2::CENTER_CENTER, "✓", sb(12.0), Color32::WHITE);
                        } else {
                            ui.painter().rect_stroke(cb, 3.0, Stroke::new(1.2_f32, stroke));
                        }
                        let name_color = if f.marked { MUTED } else { TEXT };
                        cell_text(ui, cols[1], &nd.name, reg(13.0), name_color, false);
                        let full = data.path(nd.parent);
                        let rel = full.strip_prefix(&data.root_path).map(|r| r.display().to_string()).unwrap_or_default();
                        let folder = if rel.is_empty() { "(Hauptordner)".to_string() } else { format!("…\\{rel}") };
                        cell_text(ui, cols[2], &folder, reg(12.0), MUTED, false);
                        cell_text(ui, cols[3], &fmt_time(f.mtime), reg(12.0), MUTED, true);
                        if cb_resp.clicked() {
                            acts.push(Action::ToggleMark(gi, fi));
                        } else if resp.double_clicked() {
                            acts.push(Action::ShowInParent(f.node));
                        } else if resp.clicked() {
                            acts.push(Action::Select(f.node));
                        }
                        let resp = resp.on_hover_text(data.path(f.node).display().to_string());
                        resp.context_menu(|ui| {
                            if ui.button("Im Ordner anzeigen (Treemap)").clicked() {
                                acts.push(Action::ShowInParent(f.node));
                                ui.close_menu();
                            }
                            node_menu(ui, nd, f.node, acts);
                        });
                    }
                }
            }
        });
    }

    fn dup_dialog(&mut self, ctx: &egui::Context) {
        if !self.dup_confirm {
            return;
        }
        let (n, s) = self.marked_stats();
        let (mut confirm, mut close) = (false, false);
        egui::Area::new(egui::Id::new("dim2"))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(0.0, 0.0))
            .show(ctx, |ui| {
                let r = ctx.screen_rect();
                ui.allocate_rect(r, Sense::click());
                ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(190));
            });
        egui::Window::new("dupdel")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(Frame::window(&ctx.style()).fill(Color32::from_gray(10)).rounding(14.0).inner_margin(22.0).stroke(Stroke::new(1.0_f32, Color32::from_gray(40))))
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(RichText::new("Duplikate in den Papierkorb verschieben?").font(sb(18.0)).color(TEXT));
                ui.add_space(10.0);
                ui.label(RichText::new(format!("{} Dateien  ·  {} werden frei", fmt_int(n as u64), fmt_size(s))).font(sb(14.0)).color(ACCENT));
                ui.add_space(4.0);
                ui.label(RichText::new("Von jeder Gruppe bleibt mindestens ein Exemplar erhalten. Die Dateien lassen sich aus dem Papierkorb wiederherstellen.").size(12.5).color(MUTED));
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    let b = egui::Button::new(RichText::new("In den Papierkorb").font(sb(14.0)).color(Color32::WHITE))
                        .fill(DANGER)
                        .rounding(8.0)
                        .min_size(vec2(0.0, 32.0));
                    if ui.add(b).clicked() {
                        confirm = true;
                    }
                    if ui.add(egui::Button::new("Abbrechen").rounding(8.0).min_size(vec2(0.0, 32.0))).clicked() {
                        close = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if confirm {
            self.dup_confirm = false;
            self.actions.push(Action::DeleteMarked);
        } else if close {
            self.dup_confirm = false;
        }
    }

    fn central(&mut self, ctx: &egui::Context) {
        let mut acts = Vec::new();
        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin { left: 14.0, right: 6.0, top: 4.0, bottom: 4.0 }))
            .show(ctx, |ui| {
                if let Some(job) = &self.scan {
                    scanning_ui(ui, job, &mut acts);
                } else if self.data.is_none() {
                    empty_ui(ui, &self.drives, &mut acts);
                } else {
                    self.treemap(ui, &mut acts);
                }
            });
        self.actions.extend(acts);
    }

    fn treemap(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(d) = self.data.as_ref() else { return };
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
        let area = resp.rect;
        let key = (self.current, [area.left() as i32, area.top() as i32, area.width() as i32, area.height() as i32], self.depth, self.gen);
        if self.tiles_key != Some(key) {
            self.tiles.clear();
            layout_children(d, self.current, area, 0, self.depth, &mut self.tiles);
            self.tiles_key = Some(key);
        }
        if d.node(self.current).size == 0 {
            painter.text(area.center(), Align2::CENTER_CENTER, "Dieser Ordner ist leer.", reg(16.0), MUTED);
            return;
        }
        let ctx = ui.ctx().clone();
        let hover = resp.hover_pos().and_then(|p| self.tiles.iter().rposition(|t| t.rect.contains(p)));

        // Ordner-Rahmen
        for t in self.tiles.iter().filter(|t| t.frame) {
            let r = t.rect.shrink(0.5);
            let g = [12u8, 18, 24, 30, 36, 42][(t.depth as usize).min(5)];
            painter.rect(r, 4.0, Color32::from_gray(g), Stroke::new(1.0_f32, Color32::from_gray(g + 16)));
            if r.width() > 40.0 {
                let nd = d.node(t.node);
                let mut job = LayoutJob::default();
                job.append(&nd.name, 0.0, TextFormat { font_id: sb(12.0), color: TEXT, ..Default::default() });
                job.append(&fmt_size(nd.size), 8.0, TextFormat { font_id: reg(11.5), color: MUTED, ..Default::default() });
                job.wrap = TextWrapping { max_width: r.width() - 12.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let gal = ctx.fonts(|f| f.layout_job(job));
                painter.galley(pos2(r.left() + 6.0, r.top() + 3.0), gal, TEXT);
            }
        }
        // Kacheln als ein Mesh mit Verlauf
        let mut mesh = Mesh::default();
        for (i, t) in self.tiles.iter().enumerate().filter(|(_, t)| !t.frame) {
            let r = if t.rect.width() > 4.0 && t.rect.height() > 4.0 { t.rect.shrink(0.75) } else { t.rect };
            let c = cat_color(d.node(t.node).cat);
            let (top, bot) = if hover == Some(i) { (shade(c, 1.0), shade(c, 0.70)) } else { (shade(c, 0.80), shade(c, 0.40)) };
            let b = mesh.vertices.len() as u32;
            mesh.colored_vertex(r.left_top(), top);
            mesh.colored_vertex(r.right_top(), top);
            mesh.colored_vertex(r.right_bottom(), bot);
            mesh.colored_vertex(r.left_bottom(), bot);
            mesh.add_triangle(b, b + 1, b + 2);
            mesh.add_triangle(b, b + 2, b + 3);
        }
        painter.add(Shape::mesh(mesh));
        // Beschriftungen
        for t in self.tiles.iter().filter(|t| !t.frame) {
            let r = t.rect;
            if r.width() > 46.0 && r.height() > 18.0 {
                let nd = d.node(t.node);
                let clip = painter.with_clip_rect(r.shrink(1.0));
                let g = elided(&ctx, &nd.name, reg(12.0), Color32::from_gray(245), r.width() - 10.0);
                clip.galley(pos2(r.left() + 5.0, r.top() + 3.0), g, TEXT);
                if r.height() > 36.0 {
                    let g = elided(&ctx, &fmt_size(nd.size), reg(11.0), Color32::from_white_alpha(170), r.width() - 10.0);
                    clip.galley(pos2(r.left() + 5.0, r.top() + 18.0), g, TEXT);
                }
            }
        }
        if let Some(sel) = self.selected {
            if let Some(t) = self.tiles.iter().find(|t| t.node == sel) {
                painter.rect_stroke(t.rect.shrink(1.0), 3.0, Stroke::new(2.0_f32, ACCENT));
            }
        }
        let hovered_node = hover.map(|i| self.tiles[i].node);
        if let Some(i) = hover {
            painter.rect_stroke(self.tiles[i].rect.shrink(0.5), 3.0, Stroke::new(1.5_f32, Color32::WHITE));
        }

        // Interaktion
        if resp.secondary_clicked() {
            self.ctx_node = hovered_node;
        }
        if let Some(n) = hovered_node {
            if resp.double_clicked() {
                let nd = d.node(n);
                acts.push(Action::Navigate(if nd.is_dir { n } else { nd.parent }));
            } else if resp.clicked() {
                let mut c = n;
                while d.node(c).parent != self.current && d.node(c).parent != NONE {
                    c = d.node(c).parent;
                }
                acts.push(Action::SelectScroll(c));
            }
        }
        if let Some(n) = self.ctx_node {
            let nd = d.node(n);
            resp.context_menu(|ui| node_menu(ui, nd, n, acts));
        }
        if let Some(n) = hovered_node {
            if !resp.context_menu_opened() {
                let nd = d.node(n);
                let pct = nd.size as f64 / d.node(self.current).size.max(1) as f64;
                let path = d.path(n);
                resp.on_hover_ui_at_pointer(|ui| {
                    ui.set_max_width(460.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(r, 2.5, cat_color(nd.cat));
                        ui.label(RichText::new(&*nd.name).font(sb(14.0)).color(TEXT));
                    });
                    ui.label(RichText::new(format!("{}   ·   {} des aktuellen Ordners", fmt_size(nd.size), fmt_pct(pct))).color(ACCENT));
                    if nd.is_dir {
                        ui.label(RichText::new(format!("{} Dateien", fmt_int(nd.files))).color(MUTED));
                    } else {
                        ui.label(RichText::new(cat_name(nd.cat)).color(MUTED));
                    }
                    ui.label(RichText::new(path.display().to_string()).size(11.5).color(FAINT));
                });
            }
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(i) = self.pending_delete else { return };
        let Some(d) = &self.data else { return };
        let nd = d.node(i);
        let path = d.path(i);
        let (mut confirm, mut close) = (false, false);
        egui::Area::new(egui::Id::new("dim"))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(0.0, 0.0))
            .show(ctx, |ui| {
                let r = ctx.screen_rect();
                ui.allocate_rect(r, Sense::click());
                ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(190));
            });
        egui::Window::new("loeschen")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(Frame::window(&ctx.style()).fill(Color32::from_gray(10)).rounding(14.0).inner_margin(22.0).stroke(Stroke::new(1.0_f32, Color32::from_gray(40))))
            .show(ctx, |ui| {
                ui.set_max_width(480.0);
                ui.label(RichText::new("In den Papierkorb verschieben?").font(sb(18.0)).color(TEXT));
                ui.add_space(10.0);
                ui.label(RichText::new(&*nd.name).font(sb(14.0)).color(TEXT));
                ui.label(RichText::new(path.display().to_string()).size(12.0).color(MUTED));
                ui.add_space(4.0);
                let what = if nd.is_dir { format!("Ordner mit {} Dateien", fmt_int(nd.files)) } else { "Datei".into() };
                ui.label(RichText::new(format!("{}  ·  {}", fmt_size(nd.size), what)).color(ACCENT));
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    let b = egui::Button::new(RichText::new("In den Papierkorb").font(sb(14.0)).color(Color32::WHITE))
                        .fill(DANGER)
                        .rounding(8.0)
                        .min_size(vec2(0.0, 32.0));
                    if ui.add(b).clicked() {
                        confirm = true;
                    }
                    if ui.add(egui::Button::new("Abbrechen").rounding(8.0).min_size(vec2(0.0, 32.0))).clicked() {
                        close = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if confirm {
            self.pending_delete = None;
            self.actions.push(Action::Delete(i));
        } else if close {
            self.pending_delete = None;
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if self.pending_delete.is_some() || self.dup_confirm || ctx.wants_keyboard_input() {
            return;
        }
        let (bs, back, f5, del) = ctx.input(|i| {
            (
                i.key_pressed(Key::Backspace),
                i.modifiers.alt && i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::F5),
                i.key_pressed(Key::Delete),
            )
        });
        if bs {
            self.actions.push(Action::Up);
        }
        if back {
            self.actions.push(Action::Back);
        }
        if f5 {
            if let Some(d) = &self.data {
                self.actions.push(Action::Scan(d.root_path.clone()));
            }
        }
        if del {
            if let Some(s) = self.selected {
                self.actions.push(Action::AskDelete(s));
            }
        }
    }
}

fn node_menu(ui: &mut Ui, nd: &Node, idx: u32, acts: &mut Vec<Action>) {
    if nd.is_dir && ui.button("Hineinzoomen").clicked() {
        acts.push(Action::Navigate(idx));
        ui.close_menu();
    }
    if ui.button("Öffnen").clicked() {
        acts.push(Action::Open(idx));
        ui.close_menu();
    }
    if ui.button("Im Explorer anzeigen").clicked() {
        acts.push(Action::Reveal(idx));
        ui.close_menu();
    }
    if ui.button("Pfad kopieren").clicked() {
        acts.push(Action::CopyPath(idx));
        ui.close_menu();
    }
    ui.separator();
    if ui.button(RichText::new("In den Papierkorb …").color(DANGER)).clicked() {
        acts.push(Action::AskDelete(idx));
        ui.close_menu();
    }
}

fn scanning_ui(ui: &mut Ui, job: &ScanJob, acts: &mut Vec<Action>) {
    let p = &job.progress;
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.28);
        ui.add(egui::Spinner::new().size(40.0).color(ACCENT));
        ui.add_space(18.0);
        ui.label(RichText::new(format!("Scanne {}", job.path.display())).font(sb(20.0)).color(TEXT));
        ui.add_space(14.0);
        ui.label(
            RichText::new(format!(
                "{}  Dateien     {}  Ordner     {}",
                fmt_int(p.files.load(Relaxed)),
                fmt_int(p.dirs.load(Relaxed)),
                fmt_size(p.bytes.load(Relaxed))
            ))
            .font(sb(16.0))
            .color(ACCENT),
        );
        ui.add_space(8.0);
        let cur = p.current.lock().map(|c| c.clone()).unwrap_or_default();
        ui.add(Label::new(RichText::new(cur).size(12.0).color(FAINT)).truncate());
        ui.label(RichText::new(format!("{:.0} s", job.started.elapsed().as_secs_f64())).size(12.0).color(MUTED));
        ui.add_space(20.0);
        if ui.add(egui::Button::new("Abbrechen").rounding(8.0).min_size(vec2(110.0, 30.0))).clicked() {
            acts.push(Action::Cancel);
        }
    });
}

fn empty_ui(ui: &mut Ui, drives: &[DriveInfo], acts: &mut Vec<Action>) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.2);
        ui.label(RichText::new("Wo ist mein Speicher hin?").font(sb(30.0)).color(TEXT));
        ui.add_space(6.0);
        ui.label(RichText::new("Wähle einen Ordner oder ein Laufwerk – die größten Platzfresser erscheinen als Treemap und Liste.").size(14.0).color(MUTED));
        ui.add_space(26.0);
        if primary_button(ui, "   Ordner wählen …   ") {
            acts.push(Action::ChooseFolder);
        }
        ui.add_space(34.0);
        ui.label(RichText::new("LAUFWERKE").font(sb(11.5)).color(FAINT));
        ui.add_space(10.0);
        let card = vec2(250.0, 92.0);
        let per_row = ((ui.available_width() + 14.0) / (card.x + 14.0)).floor().max(1.0) as usize;
        for chunk in drives.chunks(per_row) {
            let w = chunk.len() as f32 * (card.x + 14.0) - 14.0;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), card.y + 14.0), Sense::hover());
            let mut x = row.center().x - w / 2.0;
            for d in chunk {
                let r = Rect::from_min_size(pos2(x, row.top()), card);
                x += card.x + 14.0;
                let resp = ui.interact(r, ui.id().with(&d.root), Sense::click());
                let p = ui.painter();
                let hov = resp.hovered();
                p.rect(r, 12.0, Color32::from_gray(if hov { 16 } else { 9 }), Stroke::new(1.0_f32, if hov { ACCENT } else { Color32::from_gray(34) }));
                p.text(r.left_top() + vec2(16.0, 14.0), Align2::LEFT_TOP, &d.root, sb(20.0), TEXT);
                p.text(r.right_top() + vec2(-16.0, 19.0), Align2::RIGHT_TOP, format!("{} frei", fmt_size(d.free)), reg(12.5), MUTED);
                let used = d.total.saturating_sub(d.free);
                let frac = if d.total > 0 { used as f32 / d.total as f32 } else { 0.0 };
                p.text(r.left_top() + vec2(16.0, 46.0), Align2::LEFT_TOP, format!("{} von {} belegt", fmt_size(used), fmt_size(d.total)), reg(12.0), MUTED);
                let bar = Rect::from_min_size(pos2(r.left() + 16.0, r.bottom() - 18.0), vec2(r.width() - 32.0, 6.0));
                p.rect_filled(bar, 3.0, Color32::from_gray(28));
                p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, 6.0)), 3.0, if frac > 0.9 { DANGER } else { ACCENT });
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    acts.push(Action::Scan(PathBuf::from(&d.root)));
                }
            }
        }
    });
}

impl eframe::App for App {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_scan(ctx);
        self.keys(ctx);
        self.top_bar(ctx);
        self.status_bar(ctx);
        if self.data.is_some() && self.scan.is_none() {
            self.side_panel(ctx);
        }
        self.central(ctx);
        self.delete_dialog(ctx);
        self.dup_dialog(ctx);
        self.apply_actions(ctx);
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
    v.extreme_bg_color = Color32::BLACK;
    v.faint_bg_color = Color32::from_gray(8);
    v.override_text_color = Some(TEXT);
    v.window_stroke = Stroke::new(1.0_f32, Color32::from_gray(36));
    v.window_rounding = 10.0.into();
    v.menu_rounding = 8.0.into();
    v.window_shadow = egui::epaint::Shadow { offset: vec2(0.0, 8.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(200) };
    v.popup_shadow = v.window_shadow;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x3d, 0xd6, 0xf5, 60);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.hyperlink_color = ACCENT;
    v.slider_trailing_fill = true;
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
        s.interaction.tooltip_delay = 0.1;
        s.interaction.show_tooltips_only_when_still = false;
        use egui::TextStyle::*;
        s.text_styles.insert(Body, reg(14.0));
        s.text_styles.insert(Button, reg(14.0));
        s.text_styles.insert(Small, reg(11.5));
    });
}

fn window_icon() -> egui::IconData {
    let s = 64usize;
    let mut rgba = vec![0u8; s * s * 4];
    let rects: [(usize, usize, usize, usize, Color32); 4] = [
        (4, 4, 35, 60, ACCENT),
        (37, 4, 60, 30, CATS[0].color),
        (37, 32, 60, 45, CATS[2].color),
        (37, 47, 60, 60, CATS[5].color),
    ];
    for (x0, y0, x1, y1, c) in rects {
        for y in y0..y1 {
            for x in x0..x1 {
                let o = (y * s + x) * 4;
                rgba[o..o + 4].copy_from_slice(&[c.r(), c.g(), c.b(), 255]);
            }
        }
    }
    egui::IconData { rgba, width: s as u32, height: s as u32 }
}

fn main() -> eframe::Result<()> {
    let start = std::env::args().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Speicher-Analyse")
            .with_inner_size([1440.0, 880.0])
            .with_min_inner_size([960.0, 580.0])
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native("Speicher-Analyse", options, Box::new(|cc| Ok(Box::new(App::new(cc, start)))))
}
