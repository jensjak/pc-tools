//! Text-Bericht (Zwischenablage, `--bericht`) und Zahlenformate.

use crate::geraete::{Laufwerk, Smart};
use crate::smart::NVME_WARNUNGEN;
use std::fmt::Write;

pub fn tausender(n: u128) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}
pub fn komma(v: f64, stellen: usize) -> String {
    format!("{v:.stellen$}").replace('.', ",")
}
/// Dezimale Einheiten wie auf der Packung (1 TB = 10¹² Bytes).
pub fn bytes(b: u128) -> String {
    let einheiten = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1000.0 && i < einheiten.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        return format!("{b} B");
    }
    let st = if v < 10.0 { 2 } else if v < 100.0 { 1 } else { 0 };
    format!("{} {}", komma(v, st), einheiten[i])
}
pub fn rate(bps: f64) -> String {
    let mb = bps / 1e6;
    if mb >= 1000.0 {
        format!("{} MB/s", tausender(mb.round() as u128))
    } else if mb >= 100.0 {
        format!("{} MB/s", komma(mb, 0))
    } else {
        format!("{} MB/s", komma(mb, 1))
    }
}
pub fn stunden_text(h: u128) -> String {
    let tage = h as f64 / 24.0;
    if tage >= 365.0 {
        format!("{} h (≈ {} Jahre)", tausender(h), komma(tage / 365.25, 1))
    } else {
        format!("{} h (≈ {} Tage)", tausender(h), komma(tage, 0))
    }
}

pub fn text(laufwerke: &[Laufwerk], admin: bool) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Laufwerks-Info {} – {}", env!("CARGO_PKG_VERSION"), chrono::Local::now().format("%d.%m.%Y %H:%M"));
    if !admin {
        let _ = writeln!(s, "(ohne Administratorrechte: keine SMART-Werte)");
    }
    for l in laufwerke {
        let _ = writeln!(s, "\n=== Datenträger {}: {} ===", l.nummer, l.modell);
        let b = l.bewertung();
        let zeile = |s: &mut String, k: &str, v: String| {
            let _ = writeln!(s, "  {k:<28} {v}");
        };
        zeile(&mut s, "Hersteller", l.hersteller.clone());
        zeile(&mut s, "Seriennummer", l.seriennummer.clone());
        zeile(&mut s, "Firmware", l.firmware.clone());
        zeile(&mut s, "Art", l.art());
        zeile(&mut s, "Kapazität", if l.kein_medium { "kein Medium".into() } else { bytes(l.groesse as u128) });
        zeile(
            &mut s,
            "Zustand",
            format!("{}{}", b.zustand.text(), b.prozent.map(|p| format!(" ({p} %)")).unwrap_or_default()),
        );
        for h in &b.hinweise {
            zeile(&mut s, "", format!("! {h}"));
        }
        if let Some(t) = l.temperatur() {
            zeile(&mut s, "Temperatur", format!("{t} °C"));
        }
        for v in &l.volumes {
            zeile(
                &mut s,
                &format!("Volume {}:", v.buchstabe),
                format!("{} {} – {} von {} frei", v.name, v.dateisystem, bytes(v.frei as u128), bytes(v.gesamt as u128)),
            );
        }
        match &l.smart {
            Smart::Nvme { ident, log } => {
                if let Some(i) = ident {
                    if let Some(v) = &i.version {
                        zeile(&mut s, "NVMe-Version", v.clone());
                    }
                }
                zeile(&mut s, "Kritische Warnungen", if log.kritisch == 0 { "keine".into() } else { format!("0x{:02X}", log.kritisch) });
                for (bit, t) in NVME_WARNUNGEN.iter().enumerate() {
                    if log.kritisch & (1 << bit) != 0 {
                        zeile(&mut s, "", format!("! {t}"));
                    }
                }
                zeile(&mut s, "Verfügbare Reserve", format!("{} % (Schwelle {} %)", log.reserve, log.reserve_schwelle));
                zeile(&mut s, "Abnutzung", format!("{} %", log.abnutzung));
                zeile(&mut s, "Gelesen", bytes(log.gelesen));
                zeile(&mut s, "Geschrieben", bytes(log.geschrieben));
                zeile(&mut s, "Betriebsstunden", stunden_text(log.stunden));
                zeile(&mut s, "Einschaltvorgänge", tausender(log.einschaltungen));
                zeile(&mut s, "Unsichere Abschaltungen", tausender(log.unsicher));
                zeile(&mut s, "Medienfehler", tausender(log.medienfehler));
                zeile(&mut s, "Fehlerprotokoll-Einträge", tausender(log.fehlerlog));
                zeile(&mut s, "Zeit über Warntemperatur", format!("{} min", tausender(log.warn_min as u128)));
                zeile(&mut s, "Zeit über krit. Temperatur", format!("{} min", tausender(log.krit_min as u128)));
                for (n, t) in &log.sensoren {
                    zeile(&mut s, &format!("Temperatursensor {n}"), format!("{t} °C"));
                }
            }
            Smart::Ata { attrs, .. } => {
                let _ = writeln!(s, "  ID  Attribut                              Akt. Schl. Schw.  Rohwert");
                for a in attrs {
                    let _ = writeln!(
                        s,
                        "  {:02X}  {:<37} {:>4} {:>5} {:>5}  {}",
                        a.id,
                        a.name(),
                        a.aktuell,
                        a.schlechtester,
                        a.schwelle.map(|v| v.to_string()).unwrap_or("–".into()),
                        a.roh_wert()
                    );
                }
            }
            Smart::Keine(grund) => zeile(&mut s, "SMART", grund.clone()),
            Smart::Ausgelassen => zeile(&mut s, "SMART", "nicht abgefragt".into()),
        }
    }
    s
}
