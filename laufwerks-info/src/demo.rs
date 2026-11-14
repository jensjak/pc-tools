//! Beispieldaten, damit sich die Oberfläche auch außerhalb von Windows (Vorschau/Screenshots) ansehen lässt.

use crate::geraete::{Laufwerk, Partition, Smart, Volume, WinTemp};
use crate::smart::{AtaAttr, AtaIdent, Energiezustand, NvmeIdent, NvmeLog};

pub fn ist_admin() -> bool {
    true
}
pub fn als_admin_neu_starten() -> bool {
    false
}
pub fn fehlerdialoge_aus() {}

const TB: u64 = 1_000_000_000_000;
const GB: u64 = 1_000_000_000;

fn nvme(nr: u32, modell: &str, vid: u16, sn: &str, fw: &str, groesse: u64, temp: i32, abn: u8, gel: f64, ges: f64, h: u128, ein: u128, buchstabe: char, name: &str, frei: u64) -> Laufwerk {
    let efi = 100 * 1_000_000;
    let msr = 16 * 1_000_000;
    let mut parts = vec![];
    if buchstabe == 'C' {
        parts.push(Partition { nummer: 1, start: 1 << 20, groesse: efi, art: "EFI-System".into(), name: "EFI system partition".into(), volume: None });
        parts.push(Partition { nummer: 2, start: (1 << 20) + efi, groesse: msr, art: "Microsoft reserviert".into(), name: "Microsoft reserved partition".into(), volume: None });
        parts.push(Partition { nummer: 3, start: 2 << 27, groesse: groesse - 900_000_000, art: "Daten".into(), name: "Basic data partition".into(), volume: Some('C') });
        parts.push(Partition { nummer: 4, start: groesse - 760_000_000, groesse: 750_000_000, art: "Wiederherstellung".into(), name: String::new(), volume: None });
    } else {
        parts.push(Partition { nummer: 1, start: 1 << 20, groesse: msr, art: "Microsoft reserviert".into(), name: "Microsoft reserved partition".into(), volume: None });
        parts.push(Partition { nummer: 2, start: 2 << 24, groesse: groesse - 50_000_000, art: "Daten".into(), name: "Basic data partition".into(), volume: Some(buchstabe) });
    }
    let start = parts.iter().find(|p| p.volume.is_some()).unwrap().start;
    Laufwerk {
        nummer: nr,
        modell: modell.into(),
        hersteller: String::new(),
        seriennummer: sn.into(),
        firmware: fw.into(),
        bus: 17,
        groesse,
        wechselmedium: false,
        kein_medium: false,
        ssd: Some(true),
        trim: Some(true),
        sektor_logisch: Some(512),
        sektor_physisch: Some(512),
        win_temp: None,
        smart: Smart::Nvme {
            ident: Some(NvmeIdent {
                vid,
                seriennummer: sn.into(),
                modell: modell.into(),
                firmware: fw.into(),
                version: Some("2.0".into()),
                warn_temp: Some(84),
                krit_temp: Some(89),
                kapazitaet: groesse as u128,
                namespaces: 1,
                schreibcache: true,
                mdts: 9,
                energie: vec![
                    Energiezustand { watt: 9.0, nicht_operativ: false },
                    Energiezustand { watt: 7.5, nicht_operativ: false },
                    Energiezustand { watt: 6.0, nicht_operativ: false },
                    Energiezustand { watt: 0.05, nicht_operativ: true },
                    Energiezustand { watt: 0.005, nicht_operativ: true },
                ],
            }),
            log: NvmeLog {
                kritisch: 0,
                temp: Some(temp),
                reserve: 100,
                reserve_schwelle: 5,
                abnutzung: abn,
                gelesen: (gel * 1e12) as u128,
                geschrieben: (ges * 1e12) as u128,
                lesebefehle: 412_331_904,
                schreibbefehle: 598_120_077,
                beschaeftigt_min: 3_812,
                einschaltungen: ein,
                stunden: h,
                unsicher: 164,
                medienfehler: 0,
                fehlerlog: 0,
                warn_min: 0,
                krit_min: 0,
                sensoren: vec![(1, temp), (2, temp + 11)],
                drossel: [0, 0, 0, 0],
            },
        },
        partitionsstil: "GPT",
        partitionen: parts,
        volumes: vec![Volume { buchstabe, name: name.into(), dateisystem: "NTFS".into(), gesamt: groesse - 60_000_000, frei, start }],
    }
}

fn attr(id: u8, flags: u16, aktuell: u8, schlechtester: u8, schwelle: u8, roh: u64) -> AtaAttr {
    let b = roh.to_le_bytes();
    AtaAttr { id, flags, aktuell, schlechtester, schwelle: Some(schwelle), roh: [b[0], b[1], b[2], b[3], b[4], b[5]] }
}

pub fn erfassen(_admin: bool, _hdd: bool) -> Vec<Laufwerk> {
    let wackel = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 5 % 3) as i32 - 1;
    let mut v = vec![
        nvme(0, "CT1000T705SSD3", 0xC0A9, "2506E9A521DB", "PACR5111", TB, 52 + wackel, 2, 11.6, 17.5, 3359, 508, 'C', "", 372 * GB),
        nvme(1, "CT4000P3PSSD8", 0xC0A9, "2334E86EC8F8", "P9CR40A", 4 * TB, 41, 1, 21.5, 14.7, 7840, 900, 'D', "Assets", 2420 * GB),
        nvme(2, "Samsung SSD 990 PRO 4TB", 0x144D, "S7DPNF0XA02853N", "8B2QJXD7", 4 * TB, 41, 0, 0.489, 0.527, 111, 541, 'E', "Projekte", 3680 * GB),
        nvme(3, "WD_BLACK SN7100 2TB", 0x15B7, "25306L804305", "7615M0WD", 2 * TB, 42, 0, 6.6, 9.29, 2166, 348, 'F', "Games", 55 * GB),
    ];
    for l in &mut v {
        if let Smart::Nvme { ident: Some(i), .. } = &l.smart {
            l.hersteller = crate::smart::pci_hersteller(i.vid).unwrap_or("").into();
        }
    }
    let attrs = vec![
        attr(1, 0x0F, 83, 64, 44, 211_662_014),
        attr(3, 0x03, 91, 90, 0, 0),
        attr(4, 0x32, 100, 100, 20, 1_204),
        attr(5, 0x33, 100, 100, 10, 0),
        attr(7, 0x0F, 89, 60, 45, 812_119_445),
        attr(9, 0x32, 62, 62, 0, 33_412),
        attr(10, 0x13, 100, 100, 97, 0),
        attr(12, 0x32, 100, 100, 20, 1_198),
        attr(187, 0x32, 100, 100, 0, 0),
        attr(188, 0x32, 100, 100, 0, 0),
        attr(190, 0x22, 63, 51, 40, 37 | (30 << 16) | (49 << 24)),
        attr(192, 0x32, 100, 100, 0, 412),
        attr(193, 0x32, 97, 97, 0, 6_731),
        attr(194, 0x22, 37, 49, 0, 37 | (18 << 32)),
        attr(197, 0x12, 100, 100, 0, 2),
        attr(198, 0x10, 100, 100, 0, 0),
        attr(199, 0x3E, 200, 200, 0, 0),
        attr(240, 0x00, 100, 253, 0, 31_204),
        attr(241, 0x00, 100, 253, 0, 48_812_334_120),
        attr(242, 0x00, 100, 253, 0, 211_430_998_812),
    ];
    let g = 8 * TB;
    v.push(Laufwerk {
        nummer: 4,
        modell: "ST8000VN004-3CP101".into(),
        hersteller: "Seagate".into(),
        seriennummer: "WWZ4K1AB".into(),
        firmware: "SC60".into(),
        bus: 11,
        groesse: g,
        wechselmedium: false,
        kein_medium: false,
        ssd: Some(false),
        trim: Some(false),
        sektor_logisch: Some(512),
        sektor_physisch: Some(4096),
        win_temp: Some(WinTemp { aktuell: 37, warnung: Some(60), kritisch: Some(70) }),
        smart: Smart::Ata {
            ident: Some(AtaIdent {
                modell: "ST8000VN004-3CP101".into(),
                seriennummer: "WWZ4K1AB".into(),
                firmware: "SC60".into(),
                drehzahl: Some(7200),
                sata_max: Some(3),
                sata_aktuell: Some(3),
                sektoren: g / 512,
                trim: false,
            }),
            attrs,
        },
        partitionsstil: "GPT",
        partitionen: vec![
            Partition { nummer: 1, start: 1 << 20, groesse: 16_000_000, art: "Microsoft reserviert".into(), name: "Microsoft reserved partition".into(), volume: None },
            Partition { nummer: 2, start: 1 << 25, groesse: g - 40_000_000, art: "Daten".into(), name: "Basic data partition".into(), volume: Some('G') },
        ],
        volumes: vec![Volume { buchstabe: 'G', name: "Archiv".into(), dateisystem: "NTFS".into(), gesamt: g - 40_000_000, frei: 1_210 * GB, start: 1 << 25 }],
    });
    v.push(Laufwerk {
        nummer: 5,
        modell: "MassStorageClass".into(),
        hersteller: "Generic".into(),
        seriennummer: "000000000009".into(),
        firmware: "0009".into(),
        bus: 7,
        groesse: 0,
        wechselmedium: true,
        kein_medium: true,
        ssd: None,
        trim: None,
        sektor_logisch: None,
        sektor_physisch: None,
        win_temp: None,
        smart: Smart::Keine("Kein Medium eingelegt.".into()),
        partitionsstil: "–",
        partitionen: vec![],
        volumes: vec![],
    });
    v
}
