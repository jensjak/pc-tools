//! Laufwerke unter Windows erfassen: Gerätedaten, SMART (NVMe/ATA), Temperatur, Partitionen, Volumes.
//! Alles über DeviceIoControl, ohne WMI und ohne Zusatzprogramme.

#[cfg(windows)]
use crate::smart::{rd_i16, rd_u16, rd_u32, rd_u64};
use crate::smart::{self, AtaAttr, AtaIdent, Bewertung, NvmeIdent, NvmeLog, Zustand};
#[cfg(windows)]
use std::ffi::c_void;

// ============================================================================ Datenmodell
#[derive(Clone, Debug)]
pub enum Smart {
    Nvme { ident: Option<NvmeIdent>, log: NvmeLog },
    Ata { ident: Option<AtaIdent>, attrs: Vec<AtaAttr> },
    /// Keine SMART-Daten, mit Grund
    Keine(String),
    /// Diesmal nicht abgefragt (Festplatte, um sie nicht aufzuwecken)
    Ausgelassen,
}

#[derive(Clone, Debug)]
pub struct Partition {
    pub nummer: u32,
    pub start: u64,
    pub groesse: u64,
    pub art: String,
    pub name: String,
    pub volume: Option<char>,
}

#[derive(Clone, Debug)]
pub struct Volume {
    pub buchstabe: char,
    pub name: String,
    pub dateisystem: String,
    pub gesamt: u64,
    pub frei: u64,
    pub start: u64,
}

#[derive(Clone, Debug)]
pub struct WinTemp {
    pub aktuell: i32,
    pub warnung: Option<i32>,
    pub kritisch: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct Laufwerk {
    pub nummer: u32,
    pub modell: String,
    pub hersteller: String,
    pub seriennummer: String,
    pub firmware: String,
    pub bus: u32,
    pub groesse: u64,
    pub wechselmedium: bool,
    pub kein_medium: bool,
    pub ssd: Option<bool>,
    pub trim: Option<bool>,
    pub sektor_logisch: Option<u32>,
    pub sektor_physisch: Option<u32>,
    pub win_temp: Option<WinTemp>,
    pub smart: Smart,
    pub partitionsstil: &'static str,
    pub partitionen: Vec<Partition>,
    pub volumes: Vec<Volume>,
}

pub fn bus_name(bus: u32) -> &'static str {
    match bus {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "FireWire",
        5 => "SSA",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD-Karte",
        13 => "MMC",
        14 => "Virtuell",
        15 => "Virtuell (Datei)",
        16 => "Speicherplätze",
        17 => "NVMe",
        18 => "SCM",
        19 => "UFS",
        _ => "Unbekannt",
    }
}

impl Laufwerk {
    pub fn schluessel(&self) -> String {
        format!("{}#{}", self.nummer, self.groesse)
    }
    pub fn bus_text(&self) -> &'static str {
        bus_name(self.bus)
    }
    pub fn art(&self) -> String {
        let typ = match (self.ssd, &self.smart) {
            (_, Smart::Nvme { .. }) => "SSD",
            (Some(true), _) => "SSD",
            (Some(false), _) => "HDD",
            _ if self.bus == 17 => "SSD",
            _ => "Laufwerk",
        };
        format!("{typ} · {}", self.bus_text())
    }
    pub fn ist_hdd(&self) -> bool {
        self.ssd == Some(false)
    }
    pub fn temperatur(&self) -> Option<i32> {
        match &self.smart {
            Smart::Nvme { log, .. } if log.temp.is_some() => log.temp,
            Smart::Ata { attrs, .. } => smart::ata_attr(attrs, 194)
                .or_else(|| smart::ata_attr(attrs, 190))
                .map(|a| a.roh[0] as i32)
                .filter(|t| *t > 0 && *t < 120)
                .or_else(|| self.win_temp.as_ref().map(|w| w.aktuell)),
            _ => self.win_temp.as_ref().map(|w| w.aktuell),
        }
    }
    /// (Warnung, Kritisch) in °C
    pub fn temp_grenzen(&self) -> (Option<i32>, Option<i32>) {
        let (mut w, mut k) = (None, None);
        if let Smart::Nvme { ident: Some(i), .. } = &self.smart {
            w = i.warn_temp;
            k = i.krit_temp;
        }
        if let Some(t) = &self.win_temp {
            w = w.or(t.warnung);
            k = k.or(t.kritisch);
        }
        (w, k)
    }
    pub fn bewertung(&self) -> Bewertung {
        match &self.smart {
            Smart::Nvme { log, .. } => smart::bewerte_nvme(log),
            Smart::Ata { attrs, .. } => smart::bewerte_ata(attrs, self.ssd == Some(true)),
            _ => Bewertung { zustand: Zustand::Unbekannt, prozent: None, hinweise: Vec::new() },
        }
    }
    pub fn stunden(&self) -> Option<u128> {
        match &self.smart {
            Smart::Nvme { log, .. } => Some(log.stunden),
            Smart::Ata { attrs, .. } => smart::ata_attr(attrs, 9).map(|a| (a.roh_wert() & 0xFFFF_FFFF) as u128),
            _ => None,
        }
    }
    pub fn einschaltungen(&self) -> Option<u128> {
        match &self.smart {
            Smart::Nvme { log, .. } => Some(log.einschaltungen),
            Smart::Ata { attrs, .. } => smart::ata_attr(attrs, 12).map(|a| (a.roh_wert() & 0xFFFF_FFFF) as u128),
            _ => None,
        }
    }
    /// (Bytes, nur ungefähr?) – bei ATA ist die Einheit von Attribut 241/242 herstellerabhängig.
    pub fn geschrieben(&self) -> Option<(u128, bool)> {
        match &self.smart {
            Smart::Nvme { log, .. } => Some((log.geschrieben, false)),
            Smart::Ata { attrs, .. } => smart::ata_attr(attrs, 241).map(|a| (a.roh_wert() as u128 * 512, true)),
            _ => None,
        }
    }
    pub fn gelesen(&self) -> Option<(u128, bool)> {
        match &self.smart {
            Smart::Nvme { log, .. } => Some((log.gelesen, false)),
            Smart::Ata { attrs, .. } => smart::ata_attr(attrs, 242).map(|a| (a.roh_wert() as u128 * 512, true)),
            _ => None,
        }
    }
    pub fn belegt(&self) -> Option<(u64, u64)> {
        if self.volumes.is_empty() {
            return None;
        }
        let g: u64 = self.volumes.iter().map(|v| v.gesamt).sum();
        let f: u64 = self.volumes.iter().map(|v| v.frei).sum();
        Some((g - f.min(g), g))
    }
}

// ============================================================================ Windows-Aufrufe
#[cfg(windows)]
pub use win::{als_admin_neu_starten, erfassen, fehlerdialoge_aus, ist_admin};
#[cfg(not(windows))]
pub use crate::demo::{als_admin_neu_starten, erfassen, fehlerdialoge_aus, ist_admin};

#[cfg(windows)]
mod win {
    use super::*;
    type Handle = *mut c_void;
    const INVALID: Handle = -1isize as Handle;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const SHARE_RW: u32 = 3;
    const OPEN_EXISTING: u32 = 3;

    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: u32 = 0x0007_00A0;
    const IOCTL_DISK_GET_DRIVE_LAYOUT_EX: u32 = 0x0007_0050;
    const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
    const IOCTL_ATA_PASS_THROUGH: u32 = 0x0004_D02C;
    const SMART_RCV_DRIVE_DATA: u32 = 0x0007_C088;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *mut c_void, disp: u32, flags: u32, tmpl: Handle) -> Handle;
        fn DeviceIoControl(h: Handle, code: u32, inb: *const c_void, insz: u32, outb: *mut c_void, outsz: u32, ret: *mut u32, ov: *mut c_void) -> i32;
        fn CloseHandle(h: Handle) -> i32;
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(root: *const u16, name: *mut u16, name_len: u32, serial: *mut u32, maxlen: *mut u32, flags: *mut u32, fs: *mut u16, fs_len: u32) -> i32;
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        fn SetErrorMode(mode: u32) -> u32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn IsUserAnAdmin() -> i32;
        fn ShellExecuteW(hwnd: *mut c_void, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
    }

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn from_wide(b: &[u16]) -> String {
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf16_lossy(&b[..end])
    }

    pub fn ist_admin() -> bool {
        unsafe { IsUserAnAdmin() != 0 }
    }

    /// Startet das Programm mit UAC-Abfrage als Administrator neu. true, wenn der neue Prozess gestartet wurde.
    pub fn als_admin_neu_starten() -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        let exe = wide(&exe.to_string_lossy());
        let op = wide("runas");
        let r = unsafe { ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), exe.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
        r > 32
    }

    /// Keine „Bitte Datenträger einlegen“-Meldungen bei leeren Kartenlesern.
    pub fn fehlerdialoge_aus() {
        unsafe {
            SetErrorMode(0x0001 | 0x8000);
        }
    }

    struct Dev(Handle);
    impl Drop for Dev {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    impl Dev {
        fn oeffnen(pfad: &str, access: u32) -> Option<Dev> {
            let w = wide(pfad);
            let h = unsafe { CreateFileW(w.as_ptr(), access, SHARE_RW, std::ptr::null_mut(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            (h != INVALID && !h.is_null()).then_some(Dev(h))
        }
        fn ioctl(&self, code: u32, input: &[u8], out_len: usize) -> Option<Vec<u8>> {
            // u64-Puffer, damit die Strukturen sauber ausgerichtet sind
            let mut inb = vec![0u64; input.len().div_ceil(8).max(1)];
            unsafe { std::ptr::copy_nonoverlapping(input.as_ptr(), inb.as_mut_ptr() as *mut u8, input.len()) };
            let mut out = vec![0u64; out_len.div_ceil(8).max(1)];
            let mut ret = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    self.0,
                    code,
                    if input.is_empty() { std::ptr::null() } else { inb.as_ptr() as *const c_void },
                    input.len() as u32,
                    out.as_mut_ptr() as *mut c_void,
                    out_len as u32,
                    &mut ret,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return None;
            }
            let bytes = unsafe { std::slice::from_raw_parts(out.as_ptr() as *const u8, (ret as usize).min(out_len)) };
            Some(bytes.to_vec())
        }
        fn eigenschaft(&self, id: u32, out_len: usize) -> Option<Vec<u8>> {
            let mut q = [0u8; 12];
            q[0..4].copy_from_slice(&id.to_le_bytes());
            self.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &q, out_len).filter(|d| d.len() >= 8)
        }
        /// NVMe-Abfrage über StorageAdapter/DeviceProtocolSpecificProperty (Windows 10+).
        fn nvme(&self, prop: u32, datentyp: u32, wert: u32, unterwert: u32, len: usize) -> Option<Vec<u8>> {
            let mut q = vec![0u8; 8 + 40 + len];
            let put = |q: &mut Vec<u8>, o: usize, v: u32| q[o..o + 4].copy_from_slice(&v.to_le_bytes());
            put(&mut q, 0, prop);
            put(&mut q, 8, 3); // ProtocolTypeNvme
            put(&mut q, 12, datentyp);
            put(&mut q, 16, wert);
            put(&mut q, 20, unterwert);
            put(&mut q, 24, 40); // ProtocolDataOffset
            put(&mut q, 28, len as u32);
            let n = q.len();
            let out = self.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &q, n)?;
            let off = rd_u32(&out, 8 + 16) as usize;
            let l = (rd_u32(&out, 8 + 20) as usize).min(len);
            if off == 0 || l == 0 {
                return None;
            }
            out.get(8 + off..8 + off + l).map(|s| s.to_vec())
        }
        fn ata_befehl(&self, features: u8, befehl: u8, cyl_low: u8, cyl_high: u8) -> Option<Vec<u8>> {
            // 1. Versuch: IOCTL_ATA_PASS_THROUGH (ATA_PASS_THROUGH_EX, 48 Bytes unter x64)
            let mut b = vec![0u8; 48 + 512];
            b[0..2].copy_from_slice(&48u16.to_le_bytes());
            b[2..4].copy_from_slice(&0x0003u16.to_le_bytes()); // DRDY_REQUIRED | DATA_IN
            b[8..12].copy_from_slice(&512u32.to_le_bytes());
            b[12..16].copy_from_slice(&10u32.to_le_bytes());
            b[24..32].copy_from_slice(&48u64.to_le_bytes());
            b[40..48].copy_from_slice(&[features, 1, 1, cyl_low, cyl_high, 0xA0, befehl, 0]);
            if let Some(out) = self.ioctl(IOCTL_ATA_PASS_THROUGH, &b, b.len()) {
                let status = out.get(46).copied().unwrap_or(1);
                if status & 1 == 0 && out.len() >= 48 + 512 {
                    return Some(out[48..48 + 512].to_vec());
                }
            }
            // 2. Versuch: SMART_RCV_DRIVE_DATA (SENDCMDINPARAMS/SENDCMDOUTPARAMS)
            let mut q = [0u8; 32];
            q[0..4].copy_from_slice(&512u32.to_le_bytes());
            q[4..12].copy_from_slice(&[features, 1, 1, cyl_low, cyl_high, 0xA0, befehl, 0]);
            let out = self.ioctl(SMART_RCV_DRIVE_DATA, &q, 16 + 512)?;
            (out.len() >= 16 + 512 && out[4] == 0).then(|| out[16..16 + 512].to_vec())
        }
    }

    fn cstr_at(d: &[u8], off_pos: usize) -> String {
        let o = rd_u32(d, off_pos) as usize;
        if o == 0 || o >= d.len() {
            return String::new();
        }
        smart::ascii(&d[o..])
    }

    fn guid(b: &[u8]) -> String {
        format!(
            "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            rd_u32(b, 0),
            rd_u16(b, 4),
            rd_u16(b, 6),
            b[8],
            b[9],
            b[10],
            b[11],
            b[12],
            b[13],
            b[14],
            b[15]
        )
    }

    fn gpt_art(g: &str) -> &'static str {
        match g {
            "C12A7328-F81F-11D2-BA4B-00A0C93EC93B" => "EFI-System",
            "E3C9E316-0B5C-4DB8-817D-F92DF00215AE" => "Microsoft reserviert",
            "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7" => "Daten",
            "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC" => "Wiederherstellung",
            "5808C8AA-7E8F-42E0-85D2-E1E90434CFB3" => "LDM-Metadaten",
            "AF9B60A0-1431-4F62-BC68-3311714A69AD" => "LDM-Daten",
            "E75CAF8F-F680-4CEE-AFA3-B001E56EFC2D" => "Speicherplätze",
            "0FC63DAF-8483-4772-8E79-3D69D8477DE4" => "Linux",
            "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F" => "Linux-Swap",
            "E6D6D379-F507-44C2-A23C-238F2A3DF928" => "Linux LVM",
            "A19D880F-05FC-4D3B-A006-743F0F84911E" => "Linux RAID",
            "48465300-0000-11AA-AA11-00306543ECAC" => "Apple HFS+",
            "7C3457EF-0000-11AA-AA11-00306543ECAC" => "Apple APFS",
            _ => "Unbekannt",
        }
    }

    fn mbr_art(t: u8) -> &'static str {
        match t {
            0x07 => "NTFS/exFAT",
            0x0B | 0x0C => "FAT32",
            0x06 | 0x0E => "FAT16",
            0x27 => "Wiederherstellung",
            0xEE => "GPT-Schutz",
            0xEF => "EFI-System",
            0x83 => "Linux",
            0x82 => "Linux-Swap",
            0x8E => "Linux LVM",
            0x0F | 0x05 => "Erweitert",
            _ => "Sonstige",
        }
    }

    fn partitionen(dev: &Dev) -> (&'static str, Vec<Partition>) {
        let Some(d) = dev.ioctl(IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], 48 + 128 * 144) else { return ("–", Vec::new()) };
        let stil = match rd_u32(&d, 0) {
            0 => "MBR",
            1 => "GPT",
            _ => "RAW",
        };
        let n = rd_u32(&d, 4) as usize;
        let mut out = Vec::new();
        for i in 0..n.min(128) {
            let o = 48 + i * 144;
            let Some(e) = d.get(o..o + 144) else { break };
            let groesse = rd_u64(e, 16);
            if groesse == 0 {
                continue;
            }
            let (art, name) = if rd_u32(e, 0) == 1 {
                let g = guid(&e[32..48]);
                let name: Vec<u16> = (0..36).map(|k| rd_u16(e, 72 + 2 * k)).collect();
                (gpt_art(&g).to_string(), from_wide(&name))
            } else {
                (mbr_art(e[32]).to_string(), String::new())
            };
            out.push(Partition { nummer: rd_u32(e, 24), start: rd_u64(e, 8), groesse, art, name, volume: None });
        }
        out.sort_by_key(|p| p.start);
        (stil, out)
    }

    /// Alle Volumes mit Laufwerksbuchstaben: (Datenträgernummer, Volume)
    fn volumes() -> Vec<(u32, Volume)> {
        let maske = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if maske & (1 << i) == 0 {
                continue;
            }
            let c = (b'A' + i as u8) as char;
            let root = wide(&format!("{c}:\\"));
            let typ = unsafe { GetDriveTypeW(root.as_ptr()) };
            if typ != 2 && typ != 3 {
                continue;
            }
            let Some(dev) = Dev::oeffnen(&format!("\\\\.\\{c}:"), 0) else { continue };
            let Some(d) = dev.ioctl(IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], 8 + 24 * 16) else { continue };
            // leere Kartenleser melden ein Volume ohne Größe
            let (mut a, mut t, mut fr) = (0u64, 0u64, 0u64);
            if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut a, &mut t, &mut fr) } == 0 || t == 0 {
                continue;
            }
            let mut name = [0u16; 261];
            let mut fs = [0u16; 64];
            let (mut s, mut m, mut f) = (0u32, 0u32, 0u32);
            let ok = unsafe { GetVolumeInformationW(root.as_ptr(), name.as_mut_ptr(), 261, &mut s, &mut m, &mut f, fs.as_mut_ptr(), 64) };
            let n = rd_u32(&d, 0) as usize;
            for k in 0..n.min(16) {
                let o = 8 + 24 * k;
                out.push((
                    rd_u32(&d, o),
                    Volume {
                        buchstabe: c,
                        name: if ok != 0 { from_wide(&name) } else { String::new() },
                        dateisystem: if ok != 0 { from_wide(&fs) } else { String::new() },
                        gesamt: t,
                        frei: fr,
                        start: rd_u64(&d, o + 8),
                    },
                ));
            }
        }
        out
    }

    /// Liest alle physischen Laufwerke. `hdd_smart = false` lässt SMART bei Festplatten aus,
    /// damit regelmäßiges Abfragen schlafende Platten nicht aufweckt.
    pub fn erfassen(admin: bool, hdd_smart: bool) -> Vec<Laufwerk> {
        let vols = volumes();
        let mut out = Vec::new();
        for nr in 0..64u32 {
            let pfad = format!("\\\\.\\PhysicalDrive{nr}");
            let Some(dev) = Dev::oeffnen(&pfad, 0) else { continue };
            let Some(d) = dev.eigenschaft(0, 1024) else { continue };
            let mut lw = Laufwerk {
                nummer: nr,
                modell: cstr_at(&d, 16),
                hersteller: cstr_at(&d, 12),
                seriennummer: cstr_at(&d, 24),
                firmware: cstr_at(&d, 20),
                bus: rd_u32(&d, 28),
                groesse: 0,
                wechselmedium: d.get(10).copied().unwrap_or(0) != 0,
                kein_medium: false,
                ssd: dev.eigenschaft(7, 12).and_then(|p| p.get(8).map(|b| *b == 0)),
                trim: dev.eigenschaft(8, 12).and_then(|p| p.get(8).map(|b| *b != 0)),
                sektor_logisch: None,
                sektor_physisch: None,
                win_temp: None,
                smart: Smart::Keine(String::new()),
                partitionsstil: "–",
                partitionen: Vec::new(),
                volumes: Vec::new(),
            };
            if let Some(a) = dev.eigenschaft(6, 28) {
                lw.sektor_logisch = Some(rd_u32(&a, 16)).filter(|v| *v > 0);
                lw.sektor_physisch = Some(rd_u32(&a, 20)).filter(|v| *v > 0);
            }
            match dev.ioctl(IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], 64) {
                Some(g) if g.len() >= 32 => lw.groesse = rd_u64(&g, 24),
                _ => lw.kein_medium = true,
            }
            if let Some(t) = dev.eigenschaft(51, 24 + 16 * 8) {
                let n = rd_u16(&t, 12) as usize;
                if n > 0 && t.len() >= 24 + 16 {
                    let grenze = |v: i16| (v > 0 && v < 200).then_some(v as i32);
                    let aktuell = rd_i16(&t, 24 + 2) as i32;
                    if aktuell > -40 && aktuell < 150 && aktuell != 0 {
                        lw.win_temp = Some(WinTemp { aktuell, warnung: grenze(rd_i16(&t, 10)), kritisch: grenze(rd_i16(&t, 8)) });
                    }
                }
            }
            if !lw.kein_medium {
                let (stil, parts) = partitionen(&dev);
                lw.partitionsstil = stil;
                lw.partitionen = parts;
            }
            lw.volumes = vols.iter().filter(|(n, _)| *n == nr).map(|(_, v)| v.clone()).collect();
            lw.volumes.sort_by_key(|v| v.start);
            for p in &mut lw.partitionen {
                p.volume = lw.volumes.iter().find(|v| v.start == p.start).map(|v| v.buchstabe);
            }
            drop(dev);

            lw.smart = smart_lesen(&lw, nr, admin, hdd_smart);

            // Anzeigenamen vervollständigen
            let generisch = |s: &str| s.is_empty() || s.eq_ignore_ascii_case("NVMe") || s.eq_ignore_ascii_case("ATA") || s.eq_ignore_ascii_case("Generic");
            let vendor = lw.hersteller.clone();
            let mut hersteller = if generisch(&vendor) { None } else { Some(vendor.clone()) };
            match &lw.smart {
                Smart::Nvme { ident: Some(i), .. } => {
                    if !i.modell.is_empty() {
                        lw.modell = i.modell.clone();
                    }
                    if !i.seriennummer.is_empty() {
                        lw.seriennummer = i.seriennummer.clone();
                    }
                    if !i.firmware.is_empty() {
                        lw.firmware = i.firmware.clone();
                    }
                    if let Some(h) = smart::pci_hersteller(i.vid) {
                        hersteller = Some(h.to_string());
                    }
                }
                Smart::Ata { ident: Some(i), .. } => {
                    if !i.modell.is_empty() {
                        lw.modell = i.modell.clone();
                    }
                    if !i.seriennummer.is_empty() {
                        lw.seriennummer = i.seriennummer.clone();
                    }
                    if !i.firmware.is_empty() {
                        lw.firmware = i.firmware.clone();
                    }
                    if let Some(rpm) = i.drehzahl {
                        lw.ssd = Some(rpm == 1);
                    }
                }
                _ => {}
            }
            if hersteller.is_none() {
                hersteller = smart::hersteller_aus_modell(&lw.modell).map(str::to_string);
            }
            lw.hersteller = hersteller.unwrap_or(vendor);
            if lw.modell.is_empty() {
                lw.modell = format!("Datenträger {nr}");
            }
            out.push(lw);
        }
        out
    }

    fn smart_lesen(lw: &Laufwerk, nr: u32, admin: bool, hdd_smart: bool) -> Smart {
        if lw.kein_medium {
            return Smart::Keine("Kein Medium eingelegt.".into());
        }
        if lw.bus == 7 {
            return Smart::Keine("USB-Gerät: SMART über USB-Adapter wird nicht ausgelesen.".into());
        }
        if matches!(lw.bus, 12 | 13 | 14 | 15 | 16) {
            return Smart::Keine(format!("{}: keine SMART-Werte verfügbar.", bus_name(lw.bus)));
        }
        if !admin {
            return Smart::Keine("SMART-Werte gibt Windows nur mit Administratorrechten heraus.".into());
        }
        if lw.ist_hdd() && !hdd_smart {
            return Smart::Ausgelassen;
        }
        let Some(dev) = Dev::oeffnen(&format!("\\\\.\\PhysicalDrive{nr}"), GENERIC_READ | GENERIC_WRITE) else {
            return Smart::Keine("Laufwerk ließ sich nicht öffnen.".into());
        };
        let nvme = |dev: &Dev| -> Option<Smart> {
            let log = smart::parse_nvme_log(&dev.nvme(50, 2, 2, 0, 512)?)?;
            let ident = dev
                .nvme(49, 1, 1, 0, 4096)
                .or_else(|| dev.nvme(50, 1, 1, 0, 4096))
                .and_then(|b| smart::parse_nvme_ident(&b));
            Some(Smart::Nvme { ident, log })
        };
        let ata = |dev: &Dev| -> Option<Smart> {
            let daten = dev.ata_befehl(0xD0, 0xB0, 0x4F, 0xC2)?;
            let schwellen = dev.ata_befehl(0xD1, 0xB0, 0x4F, 0xC2);
            let attrs = smart::parse_ata(&daten, schwellen.as_deref());
            if attrs.is_empty() {
                return None;
            }
            let ident = dev.ata_befehl(0, 0xEC, 0, 0).and_then(|b| smart::parse_ata_ident(&b));
            Some(Smart::Ata { ident, attrs })
        };
        let r = if lw.bus == 17 { nvme(&dev) } else { ata(&dev).or_else(|| nvme(&dev)) };
        r.unwrap_or_else(|| Smart::Keine("Das Laufwerk oder der Treiber liefert keine SMART-Werte.".into()))
    }
}
