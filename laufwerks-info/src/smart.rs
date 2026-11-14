//! Auswertung von SMART-Daten (NVMe-Health-Log, NVMe-Identify, ATA-Attribute/-Identify).
//! Reine Byte-Auswertung ohne Windows-Aufrufe, damit sie sich testen lässt.

pub fn rd_u16(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
pub fn rd_u32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).unwrap_or(0)
}
pub fn rd_u64(b: &[u8], o: usize) -> u64 {
    b.get(o..o + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).unwrap_or(0)
}
pub fn rd_u128(b: &[u8], o: usize) -> u128 {
    b.get(o..o + 16).map(|s| u128::from_le_bytes(s.try_into().unwrap())).unwrap_or(0)
}
pub fn rd_i16(b: &[u8], o: usize) -> i16 {
    rd_u16(b, o) as i16
}
/// ASCII-Feld (NVMe-Identify, Gerätedeskriptor): bis zum ersten Nullbyte, Leerzeichen abgeschnitten.
pub fn ascii(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Zustand {
    Unbekannt,
    Gut,
    Vorsicht,
    Schlecht,
}
impl Zustand {
    pub fn text(self) -> &'static str {
        match self {
            Zustand::Unbekannt => "Unbekannt",
            Zustand::Gut => "Gut",
            Zustand::Vorsicht => "Vorsicht",
            Zustand::Schlecht => "Schlecht",
        }
    }
}

// ============================================================================ NVMe
/// NVMe-Temperaturen kommen in Kelvin; 0 heißt „nicht vorhanden“.
pub fn kelvin(k: u16) -> Option<i32> {
    (k != 0 && k != 0xFFFF).then(|| k as i32 - 273)
}

#[derive(Clone, Debug, Default)]
pub struct NvmeLog {
    pub kritisch: u8,
    pub temp: Option<i32>,
    pub reserve: u8,
    pub reserve_schwelle: u8,
    pub abnutzung: u8,
    /// Bytes (Data Units × 512 000)
    pub gelesen: u128,
    pub geschrieben: u128,
    pub lesebefehle: u128,
    pub schreibbefehle: u128,
    pub beschaeftigt_min: u128,
    pub einschaltungen: u128,
    pub stunden: u128,
    pub unsicher: u128,
    pub medienfehler: u128,
    pub fehlerlog: u128,
    pub warn_min: u32,
    pub krit_min: u32,
    /// (Sensor-Nummer 1–8, °C)
    pub sensoren: Vec<(usize, i32)>,
    /// Drosselung: Anzahl Stufe 1, Anzahl Stufe 2, Sekunden Stufe 1, Sekunden Stufe 2
    pub drossel: [u32; 4],
}

pub fn parse_nvme_log(b: &[u8]) -> Option<NvmeLog> {
    if b.len() < 232 {
        return None;
    }
    let einheit = 512_000u128;
    Some(NvmeLog {
        kritisch: b[0],
        temp: kelvin(rd_u16(b, 1)),
        reserve: b[3],
        reserve_schwelle: b[4],
        abnutzung: b[5],
        gelesen: rd_u128(b, 32).saturating_mul(einheit),
        geschrieben: rd_u128(b, 48).saturating_mul(einheit),
        lesebefehle: rd_u128(b, 64),
        schreibbefehle: rd_u128(b, 80),
        beschaeftigt_min: rd_u128(b, 96),
        einschaltungen: rd_u128(b, 112),
        stunden: rd_u128(b, 128),
        unsicher: rd_u128(b, 144),
        medienfehler: rd_u128(b, 160),
        fehlerlog: rd_u128(b, 176),
        warn_min: rd_u32(b, 192),
        krit_min: rd_u32(b, 196),
        sensoren: (0..8).filter_map(|i| kelvin(rd_u16(b, 200 + 2 * i)).map(|t| (i + 1, t))).collect(),
        drossel: [rd_u32(b, 216), rd_u32(b, 220), rd_u32(b, 224), rd_u32(b, 228)],
    })
}

pub const NVME_WARNUNGEN: [&str; 6] = [
    "Reserve unter der Schwelle",
    "Temperatur außerhalb des zulässigen Bereichs",
    "Zuverlässigkeit beeinträchtigt",
    "Nur noch lesbar",
    "Sicherung des flüchtigen Speichers fehlgeschlagen",
    "Persistenter Speicherbereich nur lesbar",
];

#[derive(Clone, Debug, Default)]
pub struct Energiezustand {
    pub watt: f32,
    pub nicht_operativ: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NvmeIdent {
    pub vid: u16,
    pub seriennummer: String,
    pub modell: String,
    pub firmware: String,
    pub version: Option<String>,
    pub warn_temp: Option<i32>,
    pub krit_temp: Option<i32>,
    pub kapazitaet: u128,
    pub namespaces: u32,
    pub schreibcache: bool,
    /// Maximale Übertragungsgröße als Zweierpotenz von Seiten (0 = unbegrenzt)
    pub mdts: u8,
    pub energie: Vec<Energiezustand>,
}

pub fn parse_nvme_ident(b: &[u8]) -> Option<NvmeIdent> {
    if b.len() < 1024 {
        return None;
    }
    let v = rd_u32(b, 80);
    let version = (v != 0).then(|| {
        let (ma, mi, te) = (v >> 16, (v >> 8) & 0xFF, v & 0xFF);
        if te > 0 {
            format!("{ma}.{mi}.{te}")
        } else {
            format!("{ma}.{mi}")
        }
    });
    let mut energie = Vec::new();
    if b.len() >= 4096 {
        let n = (b[263] as usize).min(31);
        for i in 0..=n {
            let o = 2048 + 32 * i;
            let mp = rd_u16(b, o) as f32;
            let flags = b[o + 3];
            let skala = if flags & 1 != 0 { 0.0001 } else { 0.01 };
            energie.push(Energiezustand { watt: mp * skala, nicht_operativ: flags & 2 != 0 });
        }
    }
    Some(NvmeIdent {
        vid: rd_u16(b, 0),
        seriennummer: ascii(&b[4..24]),
        modell: ascii(&b[24..64]),
        firmware: ascii(&b[64..72]),
        version,
        warn_temp: kelvin(rd_u16(b, 266)),
        krit_temp: kelvin(rd_u16(b, 268)),
        kapazitaet: rd_u128(b, 280),
        namespaces: rd_u32(b, 516),
        schreibcache: b[525] & 1 != 0,
        mdts: b[77],
        energie,
    })
}

pub fn pci_hersteller(vid: u16) -> Option<&'static str> {
    Some(match vid {
        0x144D => "Samsung",
        0xC0A9 | 0x1344 => "Micron / Crucial",
        0x15B7 => "Western Digital / SanDisk",
        0x1179 | 0x1E0F => "Kioxia",
        0x8086 => "Intel",
        0x1987 => "Phison",
        0x1C5C => "SK hynix",
        0x126F => "Silicon Motion",
        0x1CC1 => "ADATA",
        0x2646 => "Kingston",
        0x1BB1 => "Seagate",
        0x1E4B => "Maxio",
        0x1D97 => "Lexar / Longsys",
        0x1B4B => "Marvell",
        0x10EC => "Realtek",
        0x1D79 => "Transcend",
        0x1DBE => "INNOGRIT",
        0x1F40 => "Netac",
        0x1E49 => "YMTC",
        _ => return None,
    })
}

/// Hersteller aus dem Modellnamen raten (SATA/USB, wo es keine PCI-Kennung gibt).
pub fn hersteller_aus_modell(modell: &str) -> Option<&'static str> {
    let m = modell.to_ascii_uppercase();
    let tab: &[(&str, &str)] = &[
        ("SAMSUNG", "Samsung"),
        ("CT", "Crucial"),
        ("CRUCIAL", "Crucial"),
        ("MICRON", "Micron"),
        ("WDC", "Western Digital"),
        ("WD", "Western Digital"),
        ("SANDISK", "SanDisk"),
        ("ST", "Seagate"),
        ("SEAGATE", "Seagate"),
        ("TOSHIBA", "Toshiba"),
        ("KIOXIA", "Kioxia"),
        ("KINGSTON", "Kingston"),
        ("INTEL", "Intel"),
        ("HGST", "HGST"),
        ("HITACHI", "Hitachi"),
        ("SK HYNIX", "SK hynix"),
        ("ADATA", "ADATA"),
        ("TRANSCEND", "Transcend"),
        ("TS", "Transcend"),
        ("PNY", "PNY"),
        ("CORSAIR", "Corsair"),
        ("PATRIOT", "Patriot"),
        ("TEAM", "Teamgroup"),
        ("LEXAR", "Lexar"),
        ("VERBATIM", "Verbatim"),
        ("INTENSO", "Intenso"),
    ];
    let first = m.split_whitespace().next().unwrap_or("");
    for (p, name) in tab {
        if m.starts_with(&format!("{p} ")) || first == *p || (p.len() <= 2 && first.starts_with(p) && first[p.len()..].starts_with(|c: char| c.is_ascii_digit())) {
            return Some(name);
        }
    }
    for (p, name) in tab {
        if p.len() > 3 && m.starts_with(p) {
            return Some(name);
        }
    }
    None
}

pub fn bewerte_nvme(log: &NvmeLog) -> Bewertung {
    let mut b = Bewertung { zustand: Zustand::Gut, prozent: Some(100u8.saturating_sub(log.abnutzung.min(100))), hinweise: Vec::new() };
    for (bit, text) in NVME_WARNUNGEN.iter().enumerate() {
        if log.kritisch & (1 << bit) != 0 {
            b.zustand = Zustand::Schlecht;
            b.hinweise.push(format!("Kritische Warnung: {text}"));
        }
    }
    if log.reserve_schwelle > 0 && log.reserve < log.reserve_schwelle {
        b.zustand = Zustand::Schlecht;
        b.hinweise.push(format!("Reserve {} % liegt unter der Schwelle {} %", log.reserve, log.reserve_schwelle));
    }
    if log.medienfehler > 0 {
        b.zustand = b.zustand.max(Zustand::Vorsicht);
        b.hinweise.push(format!("{} Medien- und Integritätsfehler", log.medienfehler));
    }
    if log.abnutzung >= 100 {
        b.zustand = b.zustand.max(Zustand::Vorsicht);
        b.hinweise.push("Die vom Hersteller angegebene Schreib-Lebensdauer ist erreicht".into());
    } else if log.abnutzung >= 90 {
        b.zustand = b.zustand.max(Zustand::Vorsicht);
        b.hinweise.push(format!("Abnutzung {} %", log.abnutzung));
    }
    b
}

// ============================================================================ ATA
#[derive(Clone, Debug)]
pub struct AtaAttr {
    pub id: u8,
    pub flags: u16,
    pub aktuell: u8,
    pub schlechtester: u8,
    pub schwelle: Option<u8>,
    pub roh: [u8; 6],
}
impl AtaAttr {
    pub fn roh_wert(&self) -> u64 {
        let mut v = 0u64;
        for (i, b) in self.roh.iter().enumerate() {
            v |= (*b as u64) << (8 * i);
        }
        v
    }
    pub fn name(&self) -> &'static str {
        ata_name(self.id)
    }
    pub fn vorausfall(&self) -> bool {
        self.flags & 1 != 0
    }
    pub fn zustand(&self) -> Zustand {
        if let Some(s) = self.schwelle {
            if s > 0 && self.aktuell > 0 && self.aktuell <= s {
                return Zustand::Schlecht;
            }
        }
        if matches!(self.id, 5 | 197 | 198) && self.roh_wert() & 0xFFFF_FFFF > 0 {
            return Zustand::Vorsicht;
        }
        Zustand::Gut
    }
}

pub fn parse_ata(daten: &[u8], schwellen: Option<&[u8]>) -> Vec<AtaAttr> {
    let mut out = Vec::new();
    for i in 0..30 {
        let o = 2 + i * 12;
        let Some(e) = daten.get(o..o + 12) else { break };
        if e[0] == 0 {
            continue;
        }
        let schwelle = schwellen.and_then(|s| {
            (0..30).find_map(|j| {
                let t = s.get(2 + j * 12..2 + j * 12 + 2)?;
                (t[0] == e[0]).then_some(t[1])
            })
        });
        out.push(AtaAttr {
            id: e[0],
            flags: u16::from_le_bytes([e[1], e[2]]),
            aktuell: e[3],
            schlechtester: e[4],
            schwelle,
            roh: [e[5], e[6], e[7], e[8], e[9], e[10]],
        });
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct AtaIdent {
    pub modell: String,
    pub seriennummer: String,
    pub firmware: String,
    /// Wort 217: 1 = SSD, sonst Umdrehungen pro Minute
    pub drehzahl: Option<u16>,
    pub sata_max: Option<u8>,
    pub sata_aktuell: Option<u8>,
    pub sektoren: u64,
    /// TRIM laut ATA-Identify (zur Info, Windows meldet es zusätzlich selbst)
    #[allow(dead_code)]
    pub trim: bool,
}

fn word(b: &[u8], i: usize) -> u16 {
    rd_u16(b, 2 * i)
}
/// ATA-Zeichenketten liegen mit vertauschten Bytes je Wort vor.
pub fn ata_str(b: &[u8], von: usize, bis: usize) -> String {
    let mut s = Vec::new();
    for i in von..bis {
        let w = word(b, i);
        s.push((w >> 8) as u8);
        s.push((w & 0xFF) as u8);
    }
    ascii(&s)
}

pub fn parse_ata_ident(b: &[u8]) -> Option<AtaIdent> {
    if b.len() < 512 {
        return None;
    }
    let w217 = word(b, 217);
    let w76 = word(b, 76);
    let (sata_max, sata_aktuell) = if w76 == 0 || w76 == 0xFFFF {
        (None, None)
    } else {
        let max = (1..=3u8).rev().find(|g| w76 & (1 << g) != 0);
        let cur = ((word(b, 77) >> 1) & 7) as u8;
        (max, (1..=3).contains(&cur).then_some(cur))
    };
    let sektoren = if word(b, 83) & (1 << 10) != 0 {
        rd_u64(b, 200)
    } else {
        rd_u32(b, 120) as u64
    };
    Some(AtaIdent {
        modell: ata_str(b, 27, 47),
        seriennummer: ata_str(b, 10, 20),
        firmware: ata_str(b, 23, 27),
        drehzahl: (w217 != 0 && w217 != 0xFFFF).then_some(w217),
        sata_max,
        sata_aktuell,
        sektoren,
        trim: word(b, 169) & 1 != 0,
    })
}

pub fn sata_text(gen: u8) -> &'static str {
    match gen {
        1 => "SATA I (1,5 Gbit/s)",
        2 => "SATA II (3,0 Gbit/s)",
        3 => "SATA III (6,0 Gbit/s)",
        _ => "?",
    }
}

pub fn ata_attr<'a>(attrs: &'a [AtaAttr], id: u8) -> Option<&'a AtaAttr> {
    attrs.iter().find(|a| a.id == id)
}

pub fn bewerte_ata(attrs: &[AtaAttr], ssd: bool) -> Bewertung {
    let mut b = Bewertung { zustand: if attrs.is_empty() { Zustand::Unbekannt } else { Zustand::Gut }, prozent: None, hinweise: Vec::new() };
    for a in attrs {
        let z = a.zustand();
        if z > Zustand::Gut {
            b.zustand = b.zustand.max(z);
            if z == Zustand::Schlecht {
                b.hinweise.push(format!("{:02X} {}: Wert {} hat die Schwelle {} erreicht", a.id, a.name(), a.aktuell, a.schwelle.unwrap_or(0)));
            } else {
                b.hinweise.push(format!("{:02X} {}: Rohwert {}", a.id, a.name(), a.roh_wert() & 0xFFFF_FFFF));
            }
        }
    }
    if ssd {
        b.prozent = [231u8, 233, 177, 202].iter().find_map(|id| ata_attr(attrs, *id)).map(|a| a.aktuell.min(100));
    }
    b
}

#[derive(Clone, Debug)]
pub struct Bewertung {
    pub zustand: Zustand,
    /// Verbleibende Lebensdauer in Prozent (nur SSDs, wenn bekannt)
    pub prozent: Option<u8>,
    pub hinweise: Vec<String>,
}

pub fn ata_name(id: u8) -> &'static str {
    match id {
        1 => "Lesefehlerrate",
        2 => "Durchsatzleistung",
        3 => "Hochlaufzeit",
        4 => "Start/Stopp-Zyklen",
        5 => "Neu zugewiesene Sektoren",
        6 => "Lesekanal-Spielraum",
        7 => "Suchfehlerrate",
        8 => "Suchzeit-Leistung",
        9 => "Betriebsstunden",
        10 => "Hochlauf-Wiederholungen",
        11 => "Kalibrierungs-Wiederholungen",
        12 => "Einschaltvorgänge",
        13 => "Soft-Lesefehlerrate",
        22 => "Heliumstand",
        160 => "Nicht korrigierbare Sektoren",
        161 => "Gültige Reserveblöcke",
        163 => "Anfängliche defekte Blöcke",
        164 => "Löschzyklen gesamt",
        165 => "Löschzyklen maximal",
        166 => "Löschzyklen minimal",
        167 => "Defekte Blöcke (Hersteller)",
        168 => "SATA-PHY-Fehler",
        169 => "Verbleibende Lebensdauer",
        170 => "Reserveblöcke verfügbar",
        171 => "Programmierfehler",
        172 => "Löschfehler",
        173 => "Löschzyklen (Wear Leveling)",
        174 => "Unerwartete Stromausfälle",
        175 => "Stromausfallschutz",
        176 => "Löschfehler (Chip)",
        177 => "Wear Leveling Count",
        178 => "Reserveblöcke benutzt (Chip)",
        179 => "Reserveblöcke benutzt (gesamt)",
        180 => "Unbenutzte Reserveblöcke",
        181 => "Programmierfehler (gesamt)",
        182 => "Löschfehler (gesamt)",
        183 => "SATA-Herunterstufungen",
        184 => "End-to-End-Fehler",
        187 => "Gemeldete nicht korrigierbare Fehler",
        188 => "Befehls-Zeitüberschreitungen",
        189 => "Schreibvorgänge in großer Flughöhe",
        190 => "Luftstromtemperatur",
        191 => "Erschütterungen",
        192 => "Notabschaltungen",
        193 => "Lade-/Entladezyklen",
        194 => "Temperatur",
        195 => "Hardware-ECC korrigiert",
        196 => "Neuzuweisungsereignisse",
        197 => "Schwebende Sektoren",
        198 => "Nicht korrigierbare Sektoren (offline)",
        199 => "UDMA-CRC-Fehler (Kabel)",
        200 => "Schreibfehlerrate",
        201 => "Soft-Lesefehler",
        202 => "Verbleibende Lebensdauer (%)",
        206 => "Flughöhe",
        210 => "RAIN-Korrekturen",
        220 => "Plattenverschiebung",
        222 => "Stunden geladen",
        223 => "Lade-Wiederholungen",
        224 => "Lade-Reibung",
        225 => "Ladezyklen",
        226 => "Ladezeit",
        230 => "Kopf-Amplitude / Lebensdauer",
        231 => "Verbleibende Lebensdauer",
        232 => "Reserve verfügbar",
        233 => "Medien-Abnutzungsindikator",
        234 => "Löschzyklen (Durchschnitt/Max.)",
        235 => "Stromausfälle (gesichert)",
        240 => "Kopf-Flugstunden",
        241 => "Geschriebene LBAs (gesamt)",
        242 => "Gelesene LBAs (gesamt)",
        243 => "Geschriebene LBAs (erweitert)",
        244 => "Durchschnittliche Löschzyklen",
        245 => "Maximale Löschzyklen",
        246 => "Host-Schreibvorgänge gesamt",
        247 => "Host-Programmseiten",
        248 => "FTL-Programmseiten",
        249 => "NAND-Schreibvorgänge (GiB)",
        250 => "Lesefehler-Wiederholungen",
        254 => "Freifallschutz",
        _ => "Herstellerspezifisch",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvme_log_auswerten() {
        let mut b = vec![0u8; 512];
        b[1..3].copy_from_slice(&(273u16 + 41).to_le_bytes());
        b[3] = 100;
        b[4] = 10;
        b[5] = 3;
        b[48..64].copy_from_slice(&(2_000_000u128).to_le_bytes()); // 1,024 TB
        b[128..144].copy_from_slice(&(1234u128).to_le_bytes());
        b[200..202].copy_from_slice(&(273u16 + 50).to_le_bytes());
        b[204..206].copy_from_slice(&(273u16 + 38).to_le_bytes());
        let l = parse_nvme_log(&b).unwrap();
        assert_eq!(l.temp, Some(41));
        assert_eq!(l.geschrieben, 1_024_000_000_000);
        assert_eq!(l.stunden, 1234);
        assert_eq!(l.sensoren, vec![(1, 50), (3, 38)]);
        let bw = bewerte_nvme(&l);
        assert_eq!(bw.zustand, Zustand::Gut);
        assert_eq!(bw.prozent, Some(97));
        let mut b2 = b.clone();
        b2[0] = 0b100;
        assert_eq!(bewerte_nvme(&parse_nvme_log(&b2).unwrap()).zustand, Zustand::Schlecht);
        b[160] = 2;
        assert_eq!(bewerte_nvme(&parse_nvme_log(&b).unwrap()).zustand, Zustand::Vorsicht);
    }

    #[test]
    fn nvme_ident_auswerten() {
        let mut b = vec![0u8; 4096];
        b[0..2].copy_from_slice(&0x144Du16.to_le_bytes());
        b[4..24].copy_from_slice(b"S6Z2NF0W123456      ");
        let m = b"Samsung SSD 990 PRO 4TB                 ";
        b[24..64].copy_from_slice(m);
        b[64..72].copy_from_slice(b"4B2QJXD7");
        b[80..84].copy_from_slice(&0x0002_0000u32.to_le_bytes());
        b[266..268].copy_from_slice(&(273u16 + 82).to_le_bytes());
        b[263] = 1;
        b[2048..2050].copy_from_slice(&850u16.to_le_bytes());
        b[2048 + 32..2050 + 32].copy_from_slice(&50u16.to_le_bytes());
        b[2048 + 32 + 3] = 2;
        let i = parse_nvme_ident(&b).unwrap();
        assert_eq!(i.modell, "Samsung SSD 990 PRO 4TB");
        assert_eq!(i.seriennummer, "S6Z2NF0W123456");
        assert_eq!(i.version.as_deref(), Some("2.0"));
        assert_eq!(i.warn_temp, Some(82));
        assert_eq!(i.energie.len(), 2);
        assert!((i.energie[0].watt - 8.5).abs() < 1e-4);
        assert!(i.energie[1].nicht_operativ);
        assert_eq!(pci_hersteller(i.vid), Some("Samsung"));
    }

    #[test]
    fn ata_auswerten() {
        let mut d = vec![0u8; 512];
        let mut s = vec![0u8; 512];
        let mut put = |i: usize, id: u8, cur: u8, raw: u64, thr: u8| {
            let o = 2 + i * 12;
            d[o] = id;
            d[o + 3] = cur;
            d[o + 4] = cur;
            d[o + 5..o + 11].copy_from_slice(&raw.to_le_bytes()[..6]);
            s[o] = id;
            s[o + 1] = thr;
        };
        put(0, 5, 100, 0, 10);
        put(1, 9, 99, 4321, 0);
        put(2, 194, 66, 0x0030_0014_0022, 0);
        put(3, 197, 100, 3, 0);
        let a = parse_ata(&d, Some(&s));
        assert_eq!(a.len(), 4);
        assert_eq!(a[0].schwelle, Some(10));
        assert_eq!(a[1].roh_wert(), 4321);
        assert_eq!(a[2].roh[0], 0x22);
        let b = bewerte_ata(&a, false);
        assert_eq!(b.zustand, Zustand::Vorsicht);
        let mut d2 = d.clone();
        d2[2 + 3] = 9; // Attribut 5 unter Schwelle
        assert_eq!(bewerte_ata(&parse_ata(&d2, Some(&s)), false).zustand, Zustand::Schlecht);
    }

    #[test]
    fn ata_zeichenketten() {
        let mut b = vec![0u8; 512];
        // "ST4000" im ATA-Format (Bytes je Wort vertauscht) ab Wort 27
        let txt = b"ST4000DM004-2CV104                      ";
        for (i, ch) in txt.chunks(2).enumerate() {
            b[54 + 2 * i] = ch[1];
            b[54 + 2 * i + 1] = ch[0];
        }
        b[217 * 2..217 * 2 + 2].copy_from_slice(&5425u16.to_le_bytes());
        b[76 * 2..76 * 2 + 2].copy_from_slice(&0b1110u16.to_le_bytes());
        b[77 * 2..77 * 2 + 2].copy_from_slice(&(3u16 << 1).to_le_bytes());
        let i = parse_ata_ident(&b).unwrap();
        assert_eq!(i.modell, "ST4000DM004-2CV104");
        assert_eq!(i.drehzahl, Some(5425));
        assert_eq!(i.sata_max, Some(3));
        assert_eq!(i.sata_aktuell, Some(3));
        assert_eq!(hersteller_aus_modell(&i.modell), Some("Seagate"));
        assert_eq!(hersteller_aus_modell("CT1000MX500SSD1"), Some("Crucial"));
        assert_eq!(hersteller_aus_modell("Samsung SSD 870 EVO 1TB"), Some("Samsung"));
        assert_eq!(hersteller_aus_modell("WDC WD40EFRX-68N32N0"), Some("Western Digital"));
    }
}
