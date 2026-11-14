//! Tempotest: schreibt eine Testdatei und misst Lesen/Schreiben ohne Windows-Dateicache
//! (FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH). Parallelität über mehrere Threads mit je eigenem Handle.

#[cfg(windows)]
use std::fs::OpenOptions;
#[cfg(windows)]
use std::io;
#[cfg(windows)]
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

#[cfg(windows)]
const NO_BUFFERING: u32 = 0x2000_0000;
#[cfg(windows)]
const WRITE_THROUGH: u32 = 0x8000_0000;
#[cfg(windows)]
const ALIGN: usize = 4096;
pub const DATEINAME: &str = "LaufwerksInfo-Tempotest.tmp";

#[derive(Clone, Copy)]
pub struct Test {
    pub name: &'static str,
    pub info: &'static str,
    pub block: usize,
    pub threads: usize,
    pub zufall: bool,
}
pub const TESTS: [Test; 3] = [
    Test { name: "SEQ 1M · 8 Threads", info: "Sequenziell, 1-MiB-Blöcke, 8 parallele Zugriffe (große Dateien)", block: 1 << 20, threads: 8, zufall: false },
    Test { name: "RND 4K · 16 Threads", info: "Zufällig, 4-KiB-Blöcke, 16 parallele Zugriffe (viele kleine Dateien unter Last)", block: 4096, threads: 16, zufall: true },
    Test { name: "RND 4K · 1 Thread", info: "Zufällig, 4-KiB-Blöcke, ein Zugriff nach dem anderen (Programmstart, Alltag)", block: 4096, threads: 1, zufall: true },
];

#[derive(Clone, Copy, Debug, Default)]
pub struct Messung {
    pub bytes_pro_s: f64,
    pub iops: f64,
    pub latenz_us: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Stand {
    pub phase: String,
    pub anteil: f32,
    /// [Test][0 = Lesen, 1 = Schreiben]
    pub ergebnisse: [[Option<Messung>; 2]; 3],
    pub aktiv: Option<(usize, usize)>,
    pub live_bytes_pro_s: f64,
    pub fertig: bool,
    pub fehler: Option<String>,
    pub ziel: String,
    pub groesse: u64,
}

/// Ordner für die Testdatei: Wurzel des Laufwerks, auf dem Systemlaufwerk der TEMP-Ordner.
pub fn testordner(buchstabe: char) -> PathBuf {
    let root = PathBuf::from(format!("{buchstabe}:\\"));
    let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    if sys.to_ascii_uppercase().starts_with(buchstabe.to_ascii_uppercase()) {
        if let Ok(t) = std::env::var("TEMP") {
            if t.to_ascii_uppercase().starts_with(buchstabe.to_ascii_uppercase()) {
                return PathBuf::from(t);
            }
        }
    }
    root
}

#[cfg(windows)]
struct Puffer {
    v: Vec<u8>,
    off: usize,
    len: usize,
}
#[cfg(windows)]
impl Puffer {
    fn neu(len: usize, saat: u64) -> Self {
        let mut v = vec![0u8; len + ALIGN];
        let off = (ALIGN - (v.as_ptr() as usize % ALIGN)) % ALIGN;
        // nicht komprimierbarer Inhalt
        let mut x = saat | 1;
        for c in v[off..off + len].chunks_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let b = x.to_le_bytes();
            c.copy_from_slice(&b[..c.len()]);
        }
        Puffer { v, off, len }
    }
    fn get(&mut self) -> &mut [u8] {
        &mut self.v[self.off..self.off + self.len]
    }
}

#[cfg(windows)]
fn oeffnen(p: &Path, schreiben: bool) -> io::Result<std::fs::File> {
    OpenOptions::new().read(true).write(schreiben).share_mode(3).custom_flags(NO_BUFFERING | WRITE_THROUGH).open(p)
}

#[cfg(windows)]
fn status(st: &Arc<Mutex<Stand>>, f: impl FnOnce(&mut Stand)) {
    if let Ok(mut s) = st.lock() {
        f(&mut s);
    }
}

/// Führt den kompletten Test aus (blockierend, für einen eigenen Thread gedacht).
#[cfg(windows)]
pub fn ausfuehren(ordner: &Path, groesse: u64, dauer: Duration, stop: &AtomicBool, st: &Arc<Mutex<Stand>>, repaint: &(dyn Fn() + Sync)) {
    let pfad = ordner.join(DATEINAME);
    status(st, |s| {
        s.ziel = pfad.display().to_string();
        s.groesse = groesse;
    });
    let r = (|| -> io::Result<()> {
        vorbereiten(&pfad, groesse, stop, st, repaint)?;
        for richtung in 0..2 {
            for (i, t) in TESTS.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                status(st, |s| {
                    s.phase = format!("{} {}", if richtung == 0 { "Lesen" } else { "Schreiben" }, t.name);
                    s.aktiv = Some((i, richtung));
                    s.live_bytes_pro_s = 0.0;
                });
                repaint();
                std::thread::sleep(Duration::from_millis(400));
                let m = lauf(&pfad, groesse, t, richtung == 1, dauer, stop, st, repaint, 0.1 + 0.9 * (richtung * 3 + i) as f32 / 6.0)?;
                status(st, |s| s.ergebnisse[i][richtung] = Some(m));
                repaint();
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&pfad);
    status(st, |s| {
        s.fertig = true;
        s.aktiv = None;
        s.anteil = 1.0;
        s.live_bytes_pro_s = 0.0;
        if let Err(e) = r {
            s.fehler = Some(format!("{e}"));
        }
        s.phase = if s.fehler.is_some() {
            "Fehler".into()
        } else if stop.load(Ordering::Relaxed) {
            "Abgebrochen".into()
        } else {
            "Fertig".into()
        };
    });
    repaint();
}

#[cfg(windows)]
fn vorbereiten(pfad: &Path, groesse: u64, stop: &AtomicBool, st: &Arc<Mutex<Stand>>, repaint: &(dyn Fn() + Sync)) -> io::Result<()> {
    status(st, |s| {
        s.phase = "Testdatei anlegen".into();
        s.anteil = 0.0;
    });
    repaint();
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(true).share_mode(3).custom_flags(NO_BUFFERING | WRITE_THROUGH).open(pfad)?;
    f.set_len(groesse)?;
    let block = 8usize << 20;
    let mut buf = Puffer::neu(block, 0x9E37_79B9_7F4A_7C15);
    let mut pos = 0u64;
    let t0 = Instant::now();
    let mut letzte = Instant::now();
    while pos < groesse {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let n = (groesse - pos).min(block as u64) as usize;
        f.seek_write(&buf.get()[..n], pos)?;
        pos += n as u64;
        if letzte.elapsed() > Duration::from_millis(150) {
            letzte = Instant::now();
            let rate = pos as f64 / t0.elapsed().as_secs_f64();
            status(st, |s| {
                s.anteil = 0.1 * pos as f32 / groesse as f32;
                s.phase = format!("Testdatei anlegen ({:.0} %)", pos as f64 / groesse as f64 * 100.0);
                s.live_bytes_pro_s = rate;
            });
            repaint();
        }
    }
    f.sync_all()?;
    Ok(())
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn lauf(
    pfad: &Path,
    groesse: u64,
    t: &Test,
    schreiben: bool,
    dauer: Duration,
    stop: &AtomicBool,
    st: &Arc<Mutex<Stand>>,
    repaint: &(dyn Fn() + Sync),
    anteil_start: f32,
) -> io::Result<Messung> {
    let bloecke = (groesse / t.block as u64).max(1);
    let bytes = AtomicU64::new(0);
    let ops = AtomicU64::new(0);
    let lat_ns = AtomicU64::new(0);
    let fertig = AtomicUsize::new(0);
    let fehler: Mutex<Option<io::Error>> = Mutex::new(None);
    let start = Instant::now();
    let ende = start + dauer;
    std::thread::scope(|s| {
        for k in 0..t.threads {
            let (bytes, ops, lat_ns, fertig, fehler) = (&bytes, &ops, &lat_ns, &fertig, &fehler);
            s.spawn(move || {
                let r = (|| -> io::Result<()> {
                    let f = oeffnen(pfad, schreiben)?;
                    let mut buf = Puffer::neu(t.block, 0xA076_1D64_78BD_642F ^ (k as u64 + 1));
                    let mut x: u64 = 0x2545_F491_4F6C_DD1D ^ ((k as u64 + 1) << 32);
                    let mut seq = k as u64;
                    loop {
                        let jetzt = Instant::now();
                        if jetzt >= ende || stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let blk = if t.zufall {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            x % bloecke
                        } else {
                            let b = seq % bloecke;
                            seq += t.threads as u64;
                            b
                        };
                        let off = blk * t.block as u64;
                        let n = if schreiben { f.seek_write(buf.get(), off)? } else { f.seek_read(buf.get(), off)? };
                        lat_ns.fetch_add(jetzt.elapsed().as_nanos() as u64, Ordering::Relaxed);
                        bytes.fetch_add(n as u64, Ordering::Relaxed);
                        ops.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(())
                })();
                if let Err(e) = r {
                    *fehler.lock().unwrap() = Some(e);
                }
                fertig.fetch_add(1, Ordering::Relaxed);
            });
        }
        let mut vorher = (Instant::now(), 0u64);
        while fertig.load(Ordering::Relaxed) < t.threads {
            std::thread::sleep(Duration::from_millis(120));
            let b = bytes.load(Ordering::Relaxed);
            let jetzt = Instant::now();
            let rate = (b - vorher.1) as f64 / (jetzt - vorher.0).as_secs_f64().max(1e-3);
            vorher = (jetzt, b);
            let teil = (start.elapsed().as_secs_f32() / dauer.as_secs_f32()).min(1.0);
            status(st, |s| {
                s.live_bytes_pro_s = rate;
                s.anteil = anteil_start + 0.9 * teil / 6.0;
            });
            repaint();
        }
    });
    if let Some(e) = fehler.into_inner().unwrap() {
        return Err(e);
    }
    let sek = start.elapsed().as_secs_f64().max(1e-3);
    let n = ops.load(Ordering::Relaxed).max(1);
    Ok(Messung {
        bytes_pro_s: bytes.load(Ordering::Relaxed) as f64 / sek,
        iops: ops.load(Ordering::Relaxed) as f64 / sek,
        latenz_us: lat_ns.load(Ordering::Relaxed) as f64 / n as f64 / 1000.0,
    })
}

/// Nur für die Vorschau unter Linux: Beispielwerte statt echter Messung.
#[cfg(not(windows))]
pub fn ausfuehren(ordner: &Path, groesse: u64, _dauer: Duration, _stop: &AtomicBool, st: &Arc<Mutex<Stand>>, repaint: &(dyn Fn() + Sync)) {
    let werte = [[(7012.0, 6830.0, 0.0), (6762.0, 6447.0, 0.0)], [(1195.0, 291_868.0, 53.4), (2075.0, 506_498.0, 30.2)], [(62.1, 15_170.0, 64.3), (128.0, 31_330.0, 31.2)]];
    let mut s = st.lock().unwrap();
    s.ziel = ordner.join(DATEINAME).display().to_string();
    s.groesse = groesse;
    for (i, w) in werte.iter().enumerate() {
        for r in 0..2 {
            if i == 2 && r == 1 {
                continue;
            }
            s.ergebnisse[i][r] = Some(Messung { bytes_pro_s: w[r].0 * 1e6, iops: w[r].1, latenz_us: w[r].2 });
        }
    }
    s.aktiv = Some((2, 1));
    s.live_bytes_pro_s = 121e6;
    s.anteil = 0.93;
    s.phase = "Schreiben RND 4K · 1 Thread".into();
    repaint();
}
