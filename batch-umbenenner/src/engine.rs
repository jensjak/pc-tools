//! Umbenenn-Logik: Vorschau berechnen, prüfen, sicher (zweiphasig) ausführen.

use chrono::{DateTime, Local, NaiveDateTime};
use regex::{Regex, RegexBuilder};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    pub mtime: Option<SystemTime>,
    pub exif: Option<NaiveDateTime>,
}

impl Item {
    pub fn load(path: PathBuf) -> Option<Item> {
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let exif = read_exif_date(&path);
        Some(Item { size: meta.len(), mtime: meta.modified().ok(), exif, path })
    }
    pub fn name(&self) -> String {
        self.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
    pub fn stem_ext(&self) -> (String, String) {
        split_name(&self.name())
    }
    fn mdate(&self) -> Option<NaiveDateTime> {
        self.mtime.map(|t| DateTime::<Local>::from(t).naive_local())
    }
}

pub fn split_name(name: &str) -> (String, String) {
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i + 1..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

fn read_exif_date(path: &Path) -> Option<NaiveDateTime> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if !["jpg", "jpeg", "tif", "tiff", "heic", "heif", "png", "webp", "dng", "cr2", "nef", "arw"].contains(&ext.as_str()) {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    let mut r = std::io::BufReader::new(f);
    let ex = exif::Reader::new().read_from_container(&mut r).ok()?;
    let field = ex
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| ex.get_field(exif::Tag::DateTime, exif::In::PRIMARY))?;
    if let exif::Value::Ascii(ref v) = field.value {
        let s = std::str::from_utf8(v.first()?).ok()?.trim();
        return NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S").ok();
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
pub enum Case {
    Keep,
    Lower,
    Upper,
    First,
    Title,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ExtMode {
    Keep,
    Lower,
    Upper,
    Set,
}

#[derive(Clone, Copy, PartialEq)]
pub enum DateSource {
    ExifOrModified,
    Modified,
}

#[derive(Clone, Copy, PartialEq)]
pub enum SortBy {
    List,
    Name,
    Modified,
    Taken,
    Size,
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub template: String,
    pub start: i64,
    pub step: i64,
    pub digits: usize,
    pub date_src: DateSource,
    pub date_fmt: String,
    pub replace_on: bool,
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub ignore_case: bool,
    pub case: Case,
    pub spaces_on: bool,
    pub spaces_with: String,
    pub ext_mode: ExtMode,
    pub ext_new: String,
    pub sort: SortBy,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            template: "{name}".into(),
            start: 1,
            step: 1,
            digits: 3,
            date_src: DateSource::ExifOrModified,
            date_fmt: "%Y-%m-%d".into(),
            replace_on: false,
            find: String::new(),
            replace: String::new(),
            regex: false,
            ignore_case: true,
            case: Case::Keep,
            spaces_on: false,
            spaces_with: "_".into(),
            ext_mode: ExtMode::Keep,
            ext_new: String::new(),
            sort: SortBy::List,
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Status {
    Unchanged,
    Ok,
    Error(String),
}

pub struct Preview {
    /// Index in der Item-Liste (Anzeige-Reihenfolge = Sortierung)
    pub item: usize,
    pub new_name: String,
    pub status: Status,
}

pub struct PreviewResult {
    pub rows: Vec<Preview>,
    pub settings_error: Option<String>,
}

fn sort_order(items: &[Item], sort: SortBy) -> Vec<usize> {
    let mut v: Vec<usize> = (0..items.len()).collect();
    match sort {
        SortBy::List => {}
        SortBy::Name => v.sort_by_cached_key(|&i| natural_key(&items[i].name())),
        SortBy::Modified => v.sort_by_key(|&i| items[i].mtime),
        SortBy::Taken => v.sort_by_key(|&i| (items[i].exif.or_else(|| items[i].mdate()), items[i].name().to_lowercase())),
        SortBy::Size => v.sort_by_key(|&i| items[i].size),
    }
    v
}

/// Natürliche Sortierung: "bild2" vor "bild10"
fn natural_key(s: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut num = String::new();
    let mut txt = String::new();
    for ch in s.to_lowercase().chars() {
        if ch.is_ascii_digit() {
            if !txt.is_empty() {
                out.push((1, 0, std::mem::take(&mut txt)));
            }
            num.push(ch);
        } else {
            if !num.is_empty() {
                out.push((0, num.parse().unwrap_or(u64::MAX), std::mem::take(&mut num)));
            }
            txt.push(ch);
        }
    }
    if !num.is_empty() {
        out.push((0, num.parse().unwrap_or(u64::MAX), num));
    }
    if !txt.is_empty() {
        out.push((1, 0, txt));
    }
    out
}

fn apply_case(s: &str, c: Case) -> String {
    match c {
        Case::Keep => s.to_string(),
        Case::Lower => s.to_lowercase(),
        Case::Upper => s.to_uppercase(),
        Case::First => {
            let lower = s.to_lowercase();
            let mut it = lower.chars();
            match it.next() {
                Some(f) => f.to_uppercase().collect::<String>() + it.as_str(),
                None => String::new(),
            }
        }
        Case::Title => {
            let mut out = String::with_capacity(s.len());
            let mut boundary = true;
            for ch in s.chars() {
                if boundary && ch.is_alphabetic() {
                    out.extend(ch.to_uppercase());
                    boundary = false;
                } else {
                    out.extend(ch.to_lowercase());
                    if !ch.is_alphanumeric() {
                        boundary = true;
                    } else {
                        boundary = false;
                    }
                }
            }
            out
        }
    }
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn validate_name(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Name ist leer".into());
    }
    if let Some(c) = name.chars().find(|c| "<>:\"/\\|?*".contains(*c) || (*c as u32) < 32) {
        return Some(format!("Unzulässiges Zeichen „{c}“"));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("Darf nicht mit Punkt/Leerzeichen enden".into());
    }
    let stem = split_name(name).0.to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) {
        return Some("Reservierter Windows-Name".into());
    }
    if name.chars().count() > 240 {
        return Some("Name zu lang".into());
    }
    None
}

fn render_template(t: &str, item: &Item, n: i64, s: &Settings, err: &mut Option<String>) -> String {
    let (stem, _) = item.stem_ext();
    let mut out = String::new();
    let mut rest = t;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let token = &after[..close];
        match token.to_lowercase().as_str() {
            "name" => out.push_str(&stem),
            "n" | "nr" => {
                let sign = if n < 0 { "-" } else { "" };
                let _ = write!(out, "{sign}{:0width$}", n.unsigned_abs(), width = s.digits);
            }
            "datum" | "date" => {
                let dt = match s.date_src {
                    DateSource::ExifOrModified => item.exif.or_else(|| item.mdate()),
                    DateSource::Modified => item.mdate(),
                };
                match dt {
                    Some(dt) => {
                        let mut tmp = String::new();
                        if write!(tmp, "{}", dt.format(&s.date_fmt)).is_err() {
                            *err = Some("Ungültiges Datumsformat".into());
                        }
                        out.push_str(&tmp);
                    }
                    None => out.push_str("ohne-datum"),
                }
            }
            "ordner" | "folder" => {
                if let Some(p) = item.path.parent().and_then(|p| p.file_name()) {
                    out.push_str(&p.to_string_lossy());
                }
            }
            _ => {
                out.push('{');
                out.push_str(token);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

pub fn compute(items: &[Item], s: &Settings) -> PreviewResult {
    let mut settings_error = None;
    let re: Option<Regex> = if s.replace_on && !s.find.is_empty() {
        let pat = if s.regex { s.find.clone() } else { regex::escape(&s.find) };
        match RegexBuilder::new(&pat).case_insensitive(s.ignore_case).build() {
            Ok(r) => Some(r),
            Err(_) => {
                settings_error = Some("Ungültiger regulärer Ausdruck".into());
                None
            }
        }
    } else {
        None
    };

    let order = sort_order(items, s.sort);
    let mut rows = Vec::with_capacity(items.len());
    for (pos, &i) in order.iter().enumerate() {
        let item = &items[i];
        let (_, ext) = item.stem_ext();
        let n = s.start + s.step * pos as i64;
        let mut stem = render_template(&s.template, item, n, s, &mut settings_error);
        if let Some(re) = &re {
            let rep = if s.regex { s.replace.clone() } else { s.replace.replace('$', "$$") };
            stem = re.replace_all(&stem, rep.as_str()).into_owned();
        }
        stem = apply_case(&stem, s.case);
        if s.spaces_on {
            stem = stem.replace(' ', &s.spaces_with);
        }
        let ext = match s.ext_mode {
            ExtMode::Keep => ext,
            ExtMode::Lower => ext.to_lowercase(),
            ExtMode::Upper => ext.to_uppercase(),
            ExtMode::Set => s.ext_new.trim_start_matches('.').to_string(),
        };
        let new_name = if ext.is_empty() { stem } else { format!("{stem}.{ext}") };
        rows.push(Preview { item: i, new_name, status: Status::Ok });
    }

    // Prüfen: gültige Namen, doppelte Ziele, vorhandene fremde Dateien
    let old_set: HashSet<String> = items.iter().map(|it| it.path.to_string_lossy().to_lowercase()).collect();
    let mut targets: HashMap<String, usize> = HashMap::new();
    for r in &rows {
        let p = items[r.item].path.with_file_name(&r.new_name);
        *targets.entry(p.to_string_lossy().to_lowercase()).or_default() += 1;
    }
    for r in &mut rows {
        let item = &items[r.item];
        if r.new_name == item.name() {
            r.status = Status::Unchanged;
            continue;
        }
        if let Some(e) = validate_name(&r.new_name) {
            r.status = Status::Error(e);
            continue;
        }
        let p = item.path.with_file_name(&r.new_name);
        let key = p.to_string_lossy().to_lowercase();
        if targets.get(&key).copied().unwrap_or(0) > 1 {
            r.status = Status::Error("Name doppelt vergeben".into());
        } else if !old_set.contains(&key) && p.exists() {
            r.status = Status::Error("Datei existiert bereits".into());
        }
    }
    if let Some(e) = &settings_error {
        for r in &mut rows {
            if r.status != Status::Unchanged {
                r.status = Status::Error(e.clone());
            }
        }
    }
    PreviewResult { rows, settings_error }
}

/// Zweiphasiges Umbenennen (über temporäre Namen), damit Tausch/Ketten (a→b, b→a) funktionieren.
/// Liefert erfolgreiche (alt, neu)-Paare und Fehler.
pub fn apply(ops: &[(PathBuf, PathBuf)]) -> (Vec<(PathBuf, PathBuf)>, Vec<(PathBuf, String)>) {
    let pid = std::process::id();
    let mut staged = Vec::new();
    let mut failed = Vec::new();
    for (i, (old, _)) in ops.iter().enumerate() {
        let tmp = old.with_file_name(format!(".umbenenner_{pid}_{i}.tmp"));
        match std::fs::rename(old, &tmp) {
            Ok(()) => staged.push((i, tmp)),
            Err(e) => failed.push((old.clone(), e.to_string())),
        }
    }
    let mut done = Vec::new();
    for (i, tmp) in staged {
        let (old, new) = &ops[i];
        // Windows würde ein vorhandenes Ziel überschreiben – das verhindern wir ausdrücklich.
        if new.exists() {
            let _ = std::fs::rename(&tmp, old);
            failed.push((old.clone(), "Ziel existiert bereits".into()));
            continue;
        }
        match std::fs::rename(&tmp, new) {
            Ok(()) => done.push((old.clone(), new.clone())),
            Err(e) => {
                let _ = std::fs::rename(&tmp, old);
                failed.push((old.clone(), e.to_string()));
            }
        }
    }
    (done, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn item(dir: &Path, name: &str) -> Item {
        Item::load(dir.join(name)).unwrap()
    }

    #[test]
    fn vorschau_und_umbenennen() {
        let dir = std::env::temp_dir().join(format!("umb_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in ["Bild 10.JPG", "Bild 2.JPG", "bild 1.jpg", "a.txt", "b.txt", "fremd.txt"] {
            fs::write(dir.join(n), n).unwrap();
        }
        let items = vec![item(&dir, "Bild 10.JPG"), item(&dir, "Bild 2.JPG"), item(&dir, "bild 1.jpg")];

        // Natürliche Sortierung + Nummerierung + Endung klein + Leerzeichen
        let s = Settings { template: "Urlaub {n}".into(), sort: SortBy::Name, ext_mode: ExtMode::Lower, spaces_on: true, ..Default::default() };
        let r = compute(&items, &s);
        let names: Vec<(String, String)> = r.rows.iter().map(|p| (items[p.item].name(), p.new_name.clone())).collect();
        assert_eq!(names, vec![
            ("bild 1.jpg".into(), "Urlaub_001.jpg".into()),
            ("Bild 2.JPG".into(), "Urlaub_002.jpg".into()),
            ("Bild 10.JPG".into(), "Urlaub_003.jpg".into()),
        ]);
        assert!(r.rows.iter().all(|p| p.status == Status::Ok));

        // Doppelte Namen werden erkannt
        let s2 = Settings { template: "x".into(), ..Default::default() };
        let r2 = compute(&items, &s2);
        assert!(r2.rows.iter().all(|p| matches!(p.status, Status::Error(_))));

        // Kollision mit fremder Datei
        let ab = vec![item(&dir, "a.txt")];
        let s3 = Settings { template: "fremd".into(), ..Default::default() };
        assert!(matches!(compute(&ab, &s3).rows[0].status, Status::Error(_)));

        // Suchen/Ersetzen + Regex + ungültiges Zeichen
        let s4 = Settings { replace_on: true, find: r"(\d+)".into(), replace: "#$1".into(), regex: true, ..Default::default() };
        let r4 = compute(&items, &s4);
        assert_eq!(r4.rows[0].new_name, "Bild #10.JPG");
        let s5 = Settings { template: "a:b".into(), ..Default::default() };
        assert!(matches!(compute(&ab, &s5).rows[0].status, Status::Error(_)));

        // Tausch a.txt <-> b.txt funktioniert dank zwei Phasen, Inhalt wandert mit
        let ops = vec![(dir.join("a.txt"), dir.join("b.txt")), (dir.join("b.txt"), dir.join("a.txt"))];
        let (done, failed) = apply(&ops);
        assert_eq!(done.len(), 2);
        assert!(failed.is_empty());
        assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "a.txt");
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "b.txt");

        // Ziel existiert -> wird nicht überschrieben
        let (done, failed) = apply(&[(dir.join("a.txt"), dir.join("fremd.txt"))]);
        assert!(done.is_empty() && failed.len() == 1);
        assert_eq!(fs::read_to_string(dir.join("fremd.txt")).unwrap(), "fremd.txt");
        assert!(dir.join("a.txt").exists());

        // Nur Groß-/Kleinschreibung ändern
        let (done, _) = apply(&[(dir.join("bild 1.jpg"), dir.join("Bild 1.jpg"))]);
        assert_eq!(done.len(), 1);
        assert!(fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name() == "Bild 1.jpg"));

        // Titel-Schreibweise
        assert_eq!(apply_case("hallo welt-test", Case::Title), "Hallo Welt-Test");
        let _ = fs::remove_dir_all(&dir);
    }
}
