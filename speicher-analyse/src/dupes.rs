//! Duplikat-Suche: Größe → Teil-Hash (Anfang+Ende) → voller BLAKE3-Hash.
//! Hardlinks (gleiche Datei-ID) werden erkannt und nicht als Duplikat gezählt.

use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::{Instant, SystemTime};

const PART: u64 = 64 * 1024;

pub struct Candidate {
    pub node: u32,
    pub path: PathBuf,
    pub size: u64,
}

pub struct DupFile {
    pub node: u32,
    pub mtime: Option<SystemTime>,
    pub marked: bool,
}

pub struct DupGroup {
    pub size: u64,
    pub files: Vec<DupFile>,
}

impl DupGroup {
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64).saturating_sub(1)
    }
}

#[derive(Default)]
pub struct DupProgress {
    pub stage: AtomicU64,
    pub done_files: AtomicU64,
    pub total_files: AtomicU64,
    pub done_bytes: AtomicU64,
    pub total_bytes: AtomicU64,
    pub cancel: AtomicBool,
}

pub struct DupResult {
    pub groups: Vec<DupGroup>,
    pub hardlinks: u64,
    pub errors: u64,
    pub cancelled: bool,
    pub duration: f64,
    pub min_size: u64,
}

pub struct DupJob {
    pub progress: Arc<DupProgress>,
    pub rx: mpsc::Receiver<DupResult>,
}

pub fn start(cands: Vec<Candidate>, min_size: u64) -> DupJob {
    let progress = Arc::new(DupProgress::default());
    let (tx, rx) = mpsc::channel();
    let p = progress.clone();
    std::thread::spawn(move || {
        let _ = tx.send(run(cands, &p, min_size));
    });
    DupJob { progress, rx }
}

#[repr(C)]
#[derive(Default)]
struct ByHandleInfo {
    attrs: u32,
    ctime: [u32; 2],
    atime: [u32; 2],
    wtime: [u32; 2],
    vol: u32,
    size_hi: u32,
    size_lo: u32,
    links: u32,
    idx_hi: u32,
    idx_lo: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandle(h: *mut std::ffi::c_void, info: *mut ByHandleInfo) -> i32;
}

fn file_id(f: &File) -> Option<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    let mut i = ByHandleInfo::default();
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut i) };
    (ok != 0).then(|| (i.vol, ((i.idx_hi as u64) << 32) | i.idx_lo as u64))
}

fn partial_hash(c: &Candidate) -> Option<[u8; 32]> {
    let mut f = File::open(&c.path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; PART as usize];
    let n = read_full(&mut f, &mut buf)?;
    h.update(&buf[..n]);
    if c.size > PART {
        let off = c.size.saturating_sub(PART).max(PART);
        f.seek(SeekFrom::Start(off)).ok()?;
        let n = read_full(&mut f, &mut buf)?;
        h.update(&buf[..n]);
    }
    Some(*h.finalize().as_bytes())
}

fn read_full(f: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    Some(n)
}

/// Voller Hash + Datei-ID + Änderungsdatum
fn full_hash(c: &Candidate, p: &DupProgress, need_content: bool) -> Option<([u8; 32], Option<(u32, u64)>, Option<SystemTime>)> {
    let mut f = File::open(&c.path).ok()?;
    let id = file_id(&f);
    let mtime = f.metadata().ok().and_then(|m| m.modified().ok());
    if !need_content {
        p.done_bytes.fetch_add(c.size, Relaxed);
        return Some(([0; 32], id, mtime));
    }
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if p.cancel.load(Relaxed) {
            return None;
        }
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                h.update(&buf[..n]);
                p.done_bytes.fetch_add(n as u64, Relaxed);
            }
            Err(_) => return None,
        }
    }
    Some((*h.finalize().as_bytes(), id, mtime))
}

fn run(cands: Vec<Candidate>, p: &DupProgress, min_size: u64) -> DupResult {
    let t0 = Instant::now();
    let pool = rayon::ThreadPoolBuilder::new().num_threads(6).build().expect("pool");
    let mut errors = 0u64;
    let mut hardlinks = 0u64;

    // Stufe 1: nach Größe gruppieren
    p.stage.store(1, Relaxed);
    let mut by_size: HashMap<u64, Vec<Candidate>> = HashMap::new();
    for c in cands {
        by_size.entry(c.size).or_default().push(c);
    }
    let cands: Vec<Candidate> = by_size.into_values().filter(|v| v.len() > 1).flatten().collect();

    // Stufe 2: Teil-Hash
    p.stage.store(2, Relaxed);
    p.total_files.store(cands.len() as u64, Relaxed);
    let hashed: Vec<(Candidate, Option<[u8; 32]>)> = pool.install(|| {
        cands
            .into_par_iter()
            .map(|c| {
                let h = if p.cancel.load(Relaxed) { None } else { partial_hash(&c) };
                p.done_files.fetch_add(1, Relaxed);
                (c, h)
            })
            .collect()
    });
    let mut by_part: HashMap<(u64, [u8; 32]), Vec<Candidate>> = HashMap::new();
    for (c, h) in hashed {
        match h {
            Some(h) => by_part.entry((c.size, h)).or_default().push(c),
            None => errors += 1,
        }
    }
    let cands: Vec<(Candidate, [u8; 32])> = by_part
        .into_iter()
        .filter(|(_, v)| v.len() > 1)
        .flat_map(|((_, h), v)| v.into_iter().map(move |c| (c, h)))
        .collect();

    // Stufe 3: voller Hash. Bei Dateien ≤ 128 KB hat der Teil-Hash (Anfang + Rest) bereits alles gelesen.
    p.stage.store(3, Relaxed);
    p.done_files.store(0, Relaxed);
    p.total_files.store(cands.len() as u64, Relaxed);
    p.total_bytes.store(cands.iter().map(|(c, _)| c.size).sum(), Relaxed);
    type Full = Option<([u8; 32], Option<(u32, u64)>, Option<SystemTime>)>;
    let full: Vec<(Candidate, [u8; 32], Full)> = pool.install(|| {
        cands
            .into_par_iter()
            .map(|(c, ph)| {
                let r = if p.cancel.load(Relaxed) { None } else { full_hash(&c, p, c.size > 2 * PART) };
                p.done_files.fetch_add(1, Relaxed);
                (c, ph, r)
            })
            .collect()
    });
    let mut by_full: HashMap<(u64, [u8; 32]), Vec<(u32, Option<(u32, u64)>, Option<SystemTime>)>> = HashMap::new();
    for (c, ph, r) in full {
        let Some((h, id, mtime)) = r else {
            errors += 1;
            continue;
        };
        let key = if c.size > 2 * PART { h } else { ph };
        by_full.entry((c.size, key)).or_default().push((c.node, id, mtime));
    }

    let mut groups: Vec<DupGroup> = Vec::new();
    for ((size, _), mut v) in by_full {
        // Hardlinks auf dieselbe Datei zusammenfassen
        let mut seen = std::collections::HashSet::new();
        v.retain(|(_, id, _)| match id {
            Some(id) => {
                let fresh = seen.insert(*id);
                if !fresh {
                    hardlinks += 1;
                }
                fresh
            }
            None => true,
        });
        if v.len() > 1 {
            groups.push(DupGroup {
                size,
                files: v.into_iter().map(|(node, _, mtime)| DupFile { node, mtime, marked: false }).collect(),
            });
        }
    }
    groups.sort_unstable_by(|a, b| b.wasted().cmp(&a.wasted()));

    DupResult {
        groups,
        hardlinks,
        errors,
        cancelled: p.cancel.load(Relaxed),
        duration: t0.elapsed().as_secs_f64(),
        min_size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn findet_duplikate_und_ignoriert_hardlinks() {
        let dir = std::env::temp_dir().join(format!("dup_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let mut big2 = big.clone();
        big2[150_000] ^= 0xff; // gleiche Größe, gleicher Anfang/Ende, anderer Inhalt in der Mitte
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("a.txt", b"hallo welt".to_vec()),
            ("sub/a_kopie.txt", b"hallo welt".to_vec()),
            ("b.txt", b"hallo WELT".to_vec()), // gleiche Größe, anderer Inhalt
            ("big1.bin", big.clone()),
            ("sub/big2.bin", big.clone()),
            ("big3.bin", big.clone()),
            ("big_anders.bin", big2),
        ];
        for (n, d) in &files {
            fs::write(dir.join(n), d).unwrap();
        }
        fs::hard_link(dir.join("big1.bin"), dir.join("big1_hardlink.bin")).unwrap();
        let mut names: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
        names.push("big1_hardlink.bin");
        let cands: Vec<Candidate> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let path = dir.join(n);
                Candidate { node: i as u32, size: fs::metadata(&path).unwrap().len(), path }
            })
            .collect();
        let r = run(cands, &DupProgress::default(), 1);
        let mut groups: Vec<Vec<&str>> = r
            .groups
            .iter()
            .map(|g| {
                let mut v: Vec<&str> = g.files.iter().map(|f| names[f.node as usize]).collect();
                v.sort();
                v
            })
            .collect();
        groups.sort();
        println!("{groups:?} hardlinks={} errors={}", r.hardlinks, r.errors);
        assert_eq!(r.hardlinks, 1);
        assert_eq!(r.errors, 0);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups.iter().find(|g| g.contains(&"a.txt")).unwrap(), &vec!["a.txt", "sub/a_kopie.txt"]);
        let bg = groups.iter().find(|g| g.iter().any(|n| n.starts_with("big"))).unwrap();
        assert_eq!(bg.len(), 3, "{bg:?}");
        assert!(!bg.contains(&"big_anders.bin"));
        assert_eq!(r.groups.iter().map(|g| g.wasted()).sum::<u64>(), 10 + 2 * 300_000);
        let _ = fs::remove_dir_all(&dir);
    }
}
