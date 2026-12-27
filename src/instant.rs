//! Sofortsuche: liest das Dateiverzeichnis (MFT) lokaler NTFS-Laufwerke
//! direkt ein und sucht darin im Arbeitsspeicher. Aktuell gehalten wird es über
//! das Änderungsjournal, gelesen jeweils zu Beginn einer Suche – im Leerlauf
//! passiert nichts. Beides erlaubt Windows nur Administratoren.

use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, MFT_ENUM_DATA_V0, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
    USN_REASON_BASIC_INFO_CHANGE, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME,
};
use windows::core::HSTRING;

use crate::fsutil::{Entry, wildcard_match};
use crate::search::SearchMsg;

/// So viele Treffer werden höchstens angezeigt (die besten zuerst).
const LIMIT: usize = 1000;
/// MFT-Nummer des Stammordners, auf jedem NTFS-Laufwerk gleich.
const ROOT: u32 = 5;

const EXISTS: u8 = 1;
const HIDDEN: u8 = 2;

// ---------------------------------------------------------------------------
// Verzeichnis im Speicher
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct Node {
    parent: u32,
    name: u32,
    lower: u32,
    name_len: u16,
    lower_len: u16,
    flags: u8,
}

/// Alle Namen eines Laufwerks; Stelle in `nodes` = Nummer in der MFT.
#[derive(Default)]
struct Index {
    nodes: Vec<Node>,
    /// Namen hintereinander, ggf. gefolgt von ihrer kleingeschriebenen Form.
    pool: String,
    /// Bytes in `pool`, die zu nichts mehr gehören.
    dead: usize,
}

impl Index {
    fn name(&self, n: &Node) -> &str {
        &self.pool[n.name as usize..n.name as usize + n.name_len as usize]
    }

    fn lower(&self, n: &Node) -> &str {
        &self.pool[n.lower as usize..n.lower as usize + n.lower_len as usize]
    }

    fn set(&mut self, id: u64, parent: u64, name: &str, hidden: bool) {
        // Weit jenseits realer Laufwerke; schützt vor unsinnigem Speicherbedarf.
        if id >= 1 << 28 || self.pool.len() + 2 * name.len() > u32::MAX as usize {
            return;
        }
        let i = id as usize;
        if i >= self.nodes.len() {
            self.nodes.resize(i + 1, Node::default());
        }
        let flags = EXISTS | if hidden { HIDDEN } else { 0 };
        let parent = u32::try_from(parent).unwrap_or(u32::MAX);
        let old = self.nodes[i];
        if old.flags & EXISTS != 0 {
            if self.name(&old) == name {
                self.nodes[i] = Node { parent, flags, ..old };
                return;
            }
            self.remove(id);
        }
        let push = |pool: &mut String, s: &str| {
            let at = pool.len() as u32;
            pool.push_str(s);
            (at, s.len() as u16)
        };
        let (at, name_len) = push(&mut self.pool, name);
        let low = name.to_lowercase();
        let (lower, lower_len) = if low == name { (at, name_len) } else { push(&mut self.pool, &low) };
        self.nodes[i] = Node { parent, name: at, lower, name_len, lower_len, flags };
    }

    fn remove(&mut self, id: u64) {
        if let Some(n) = self.nodes.get_mut(id as usize) {
            self.dead += n.name_len as usize + if n.lower == n.name { 0 } else { n.lower_len as usize };
            *n = Node::default();
        }
    }

    /// Speicher gelöschter Namen freigeben, sobald er überwiegt.
    fn compact(&mut self) {
        if self.dead < 16 << 20 || self.dead < self.pool.len() / 2 {
            return;
        }
        let old = std::mem::take(self);
        for (i, n) in old.nodes.iter().enumerate().filter(|(_, n)| n.flags & EXISTS != 0) {
            self.set(i as u64, n.parent as u64, old.name(n), n.flags & HIDDEN != 0);
        }
    }

    /// Kette bis zum Stammordner (ohne diesen); `None` bei verwaisten Einträgen.
    fn chain(&self, id: u32) -> Option<Vec<&Node>> {
        let mut out = Vec::new();
        let mut at = id;
        while at != ROOT {
            let n = self.nodes.get(at as usize).filter(|n| n.flags & EXISTS != 0)?;
            out.push(n);
            if out.len() > 1000 {
                return None;
            }
            at = n.parent;
        }
        Some(out)
    }

    fn folder(&self, letter: char, id: u32) -> Option<String> {
        let mut path = format!("{letter}:");
        for n in self.chain(id)?.iter().skip(1).rev() {
            path.push('\\');
            path.push_str(self.name(n));
        }
        if path.len() == 2 {
            path.push('\\');
        }
        Some(path)
    }

    fn search(&self, m: &Matcher, show_hidden: bool, cancel: &AtomicBool) -> Hits {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
        let size = self.nodes.len().div_ceil(threads).max(1);
        std::thread::scope(|s| {
            let parts: Vec<_> = self
                .nodes
                .chunks(size)
                .enumerate()
                .map(|(c, part)| {
                    s.spawn(move || {
                        let mut hits = Hits::default();
                        for (i, n) in part.iter().enumerate() {
                            if i % 4096 == 0 && cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            if n.flags & EXISTS == 0 {
                                continue;
                            }
                            let Some(rank) = m.rank(self.lower(n)) else { continue };
                            let id = (c * size + i) as u32;
                            if id == ROOT {
                                continue;
                            }
                            let Some(chain) = self.chain(id) else { continue };
                            if !show_hidden && chain.iter().any(|n| n.flags & HIDDEN != 0) {
                                hits.hidden += 1;
                            } else {
                                hits.found.push((rank, id));
                            }
                        }
                        hits
                    })
                })
                .collect();
            let mut all = Hits::default();
            for p in parts {
                let h = p.join().unwrap_or_default();
                all.hidden += h.hidden;
                all.found.extend(h.found);
            }
            all
        })
    }
}

#[derive(Default)]
struct Hits {
    /// (Rang, MFT-Nummer), kleiner Rang = besser
    found: Vec<(u32, u32)>,
    hidden: usize,
}

/// Alle Wörter müssen im Namen vorkommen; mit `*`/`?` gilt das Muster als Ganzes.
struct Matcher {
    query: String,
    terms: Vec<String>,
    wildcard: bool,
}

impl Matcher {
    fn new(text: &str) -> Self {
        let query = text.trim().to_lowercase();
        Matcher { terms: query.split_whitespace().map(String::from).collect(), wildcard: query.contains(['*', '?']), query }
    }

    /// Genauer Name vor Wortanfang vor Rest, darin kurze Namen zuerst.
    fn rank(&self, lower: &str) -> Option<u32> {
        let hit = if self.wildcard { wildcard_match(&self.query, lower) } else { self.terms.iter().all(|t| lower.contains(t.as_str())) };
        if !hit {
            return None;
        }
        let class = match lower.strip_prefix(self.query.as_str()) {
            Some(rest) if rest.is_empty() || (rest.starts_with('.') && !rest[1..].contains('.')) => 0,
            Some(_) => 1,
            None => 2,
        };
        Some(class << 16 | lower.len() as u32)
    }
}

// ---------------------------------------------------------------------------
// Windows: MFT und Änderungsjournal
// ---------------------------------------------------------------------------

struct Record {
    id: u64,
    parent: u64,
    reason: u32,
    hidden: bool,
    name: String,
}

/// Zerlegt den Puffer beider Aufrufe: 8 Byte Fortsetzungspunkt, dann `USN_RECORD_V2`.
fn records(buf: &[u8]) -> (u64, Vec<Record>) {
    let u16_at = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let u32_at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let u64_at = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    if buf.len() < 8 {
        return (0, Vec::new());
    }
    let mut out = Vec::new();
    let mut rest = &buf[8..];
    while rest.len() >= 60 {
        let len = u32_at(rest, 0) as usize;
        if len < 60 || len > rest.len() {
            break;
        }
        let r = &rest[..len];
        let (nlen, noff) = (u16_at(r, 56) as usize, u16_at(r, 58) as usize);
        if u16_at(r, 4) == 2 && noff + nlen <= len {
            let name: Vec<u16> = r[noff..noff + nlen].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            // Obere 16 Bit = Wiederverwendungszähler, für uns unwichtig.
            const NR: u64 = (1 << 48) - 1;
            out.push(Record {
                id: u64_at(r, 8) & NR,
                parent: u64_at(r, 16) & NR,
                reason: u32_at(r, 40),
                hidden: u32_at(r, 52) & 2 != 0,
                name: String::from_utf16_lossy(&name),
            });
        }
        rest = &rest[len..];
    }
    (u64_at(buf, 0), out)
}

/// Wird nur kurz geöffnet, damit sich USB-Laufwerke jederzeit auswerfen lassen.
struct VolumeHandle(std::fs::File);

impl VolumeHandle {
    fn open(letter: char) -> windows::core::Result<Self> {
        Ok(VolumeHandle(std::fs::File::open(format!(r"\\.\{letter}:"))?))
    }

    /// Ruft einen Steuerbefehl auf; Ergebnis ist die Zahl gelieferter Bytes.
    fn control<I>(&self, code: u32, input: Option<&I>, out: &mut [u64]) -> windows::core::Result<usize> {
        let mut got = 0u32;
        unsafe {
            DeviceIoControl(
                HANDLE(self.0.as_raw_handle()),
                code,
                input.map(|i| std::ptr::from_ref(i).cast::<c_void>()),
                input.map_or(0, |_| size_of::<I>() as u32),
                Some(out.as_mut_ptr().cast()),
                size_of_val(out) as u32,
                Some(&mut got),
                None,
            )?;
        }
        Ok(got as usize)
    }

    /// (Journal-Kennung, nächste Position); `None`, wenn das Laufwerk keins führt.
    fn journal(&self) -> Option<(u64, i64)> {
        let mut out = [0u64; 16];
        let got = self.control::<()>(FSCTL_QUERY_USN_JOURNAL, None, &mut out).ok()?;
        // USN_JOURNAL_DATA_V0: Kennung, FirstUsn, NextUsn …
        (got >= size_of::<USN_JOURNAL_DATA_V0>()).then_some((out[0], out[2] as i64))
    }
}

fn bytes(buf: &[u64], len: usize) -> &[u8] {
    // u64 → u8: immer gültig ausgerichtet, Länge auf den Puffer begrenzt.
    unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), len.min(size_of_val(buf))) }
}

struct Volume {
    index: Index,
    journal: Option<(u64, i64)>,
    built: Instant,
}

impl Volume {
    fn build(letter: char, progress: &Progress) -> Result<Self, String> {
        let fail = |e: windows::core::Error| tf!("Laufwerk {letter}: lässt sich nicht einlesen ({})", "Drive {letter}: can’t be read ({})", e.message());
        let h = VolumeHandle::open(letter).map_err(fail)?;
        // Position vor dem Einlesen merken: Was sich währenddessen ändert,
        // holt das erste Aktualisieren nach.
        let journal = h.journal();
        let mut index = Index::default();
        let mut buf = vec![0u64; 1 << 17];
        let mut at = MFT_ENUM_DATA_V0 { StartFileReferenceNumber: 0, LowUsn: 0, HighUsn: i64::MAX };
        loop {
            let got = match h.control(FSCTL_ENUM_USN_DATA, Some(&at), &mut buf) {
                Ok(n) => n,
                // ERROR_HANDLE_EOF: alles gelesen
                Err(e) if e.code().0 as u32 == 0x8007_0026 => break,
                Err(e) => return Err(fail(e)),
            };
            let (next, recs) = records(bytes(&buf, got));
            if recs.is_empty() && next <= at.StartFileReferenceNumber {
                break;
            }
            for r in &recs {
                index.set(r.id, r.parent, &r.name, r.hidden);
            }
            progress.add(recs.len());
            at.StartFileReferenceNumber = next;
        }
        Ok(Volume { index, journal, built: Instant::now() })
    }

    /// Änderungen seit dem letzten Mal übernehmen. `false`: neu einlesen nötig.
    fn update(&mut self, letter: char) -> bool {
        let Some((id, mut next)) = self.journal else {
            return self.built.elapsed() < Duration::from_secs(30);
        };
        let Ok(h) = VolumeHandle::open(letter) else { return false };
        if h.journal().is_none_or(|(now, _)| now != id) {
            return false;
        }
        let mut buf = vec![0u64; 1 << 15];
        loop {
            let ask = READ_USN_JOURNAL_DATA_V0 {
                StartUsn: next,
                ReasonMask: USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_RENAME_NEW_NAME | USN_REASON_BASIC_INFO_CHANGE,
                UsnJournalID: id,
                ..Default::default()
            };
            // Schlägt fehl, wenn das Journal die Stelle schon überschrieben hat.
            let Ok(got) = h.control(FSCTL_READ_USN_JOURNAL, Some(&ask), &mut buf) else { return false };
            let (to, recs) = records(bytes(&buf, got));
            apply(&mut self.index, &recs);
            if to as i64 <= next {
                break;
            }
            next = to as i64;
        }
        self.journal = Some((id, next));
        self.index.compact();
        true
    }
}

fn apply(index: &mut Index, recs: &[Record]) {
    for r in recs {
        if r.reason & USN_REASON_FILE_DELETE != 0 {
            index.remove(r.id);
        } else {
            index.set(r.id, r.parent, &r.name, r.hidden);
        }
    }
}

/// Lokale NTFS-Laufwerke; nur sie lassen sich direkt einlesen.
pub fn is_ntfs(letter: char) -> bool {
    let root = HSTRING::from(format!("{letter}:\\"));
    let mut fs = [0u16; 32];
    unsafe {
        matches!(GetDriveTypeW(&root), 2 | 3)
            && GetVolumeInformationW(&root, None, None, None, None, Some(&mut fs)).is_ok()
            && String::from_utf16_lossy(&fs).trim_end_matches('\0') == "NTFS"
    }
}

/// Darf die Sofortsuche hier laufen?
pub fn allowed() -> bool {
    test_root().is_some() || crate::elevate::is_admin()
}

/// Nur für Tests der Oberfläche ohne Adminrechte (Debug-Builds): statt der MFT
/// wird dieser Ordner auf herkömmliche Weise eingelesen.
fn test_root() -> Option<PathBuf> {
    if cfg!(debug_assertions) { std::env::var_os("FERROFILES_TEST_INDEX").map(PathBuf::from) } else { None }
}

fn walk(root: &Path) -> Index {
    use std::os::windows::fs::MetadataExt;
    let mut index = Index::default();
    let mut id = 100u64;
    let mut parent = ROOT as u64;
    for c in root.components().skip(2) {
        index.set(id, parent, &c.as_os_str().to_string_lossy(), false);
        parent = id;
        id += 1;
    }
    let mut todo = vec![(root.to_path_buf(), parent)];
    while let Some((dir, parent)) = todo.pop() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            index.set(id, parent, &e.file_name().to_string_lossy(), m.file_attributes() & 2 != 0);
            if m.is_dir() {
                todo.push((e.path(), id));
            }
            id += 1;
        }
    }
    index
}

// ---------------------------------------------------------------------------
// Dienst: ein Hintergrund-Thread hält die Verzeichnisse und beantwortet Suchen
// ---------------------------------------------------------------------------

struct Progress {
    count: Arc<AtomicUsize>,
    ctx: eframe::egui::Context,
}

impl Progress {
    fn add(&self, n: usize) {
        self.count.fetch_add(n, Ordering::Relaxed);
        self.ctx.request_repaint_after(Duration::from_millis(100));
    }
}

pub struct Request {
    pub drives: Vec<char>,
    /// Leer: Verzeichnis nur schon einmal vorbereiten.
    pub text: String,
    pub show_hidden: bool,
    pub cancel: Arc<AtomicBool>,
    pub tx: Sender<SearchMsg>,
}

pub struct Engine {
    tx: Sender<Request>,
    /// Zahl gelesener Einträge, solange ein Laufwerk eingelesen wird, sonst 0.
    pub reading: Arc<AtomicUsize>,
}

impl Engine {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let (tx, rx) = unbounded();
        let reading = Arc::new(AtomicUsize::new(0));
        let progress = Progress { count: Arc::clone(&reading), ctx };
        std::thread::spawn(move || serve(&rx, &progress));
        Engine { tx, reading }
    }

    pub fn send(&self, r: Request) {
        let _ = self.tx.send(r);
    }
}

fn serve(rx: &Receiver<Request>, progress: &Progress) {
    let mut volumes: HashMap<char, Volume> = HashMap::new();
    for req in rx {
        // Beim Tippen überholt: gar nicht erst anfangen.
        if req.cancel.load(Ordering::Relaxed) {
            continue;
        }
        let errors = refresh(&mut volumes, &req.drives, progress);
        progress.count.store(0, Ordering::Relaxed);
        if !req.text.trim().is_empty() {
            answer(&volumes, &req, errors, &progress.ctx);
        }
        let _ = req.tx.send(SearchMsg::Done);
        progress.ctx.request_repaint();
    }
}

/// Bringt die gewünschten Laufwerke gleichzeitig auf den neuesten Stand.
fn refresh(volumes: &mut HashMap<char, Volume>, drives: &[char], progress: &Progress) -> Vec<String> {
    if let Some(root) = test_root() {
        volumes.clear();
        let letter = root.to_string_lossy().chars().next().unwrap_or('C');
        volumes.insert(letter, Volume { index: walk(&root), journal: None, built: Instant::now() });
        return Vec::new();
    }
    let old: Vec<(char, Option<Volume>)> = drives.iter().map(|d| (*d, volumes.remove(d))).collect();
    let mut errors = Vec::new();
    std::thread::scope(|s| {
        let work: Vec<_> = old
            .into_iter()
            .map(|(d, v)| {
                s.spawn(move || {
                    let current = v.and_then(|mut v| v.update(d).then_some(v));
                    (d, current.map_or_else(|| Volume::build(d, progress), Ok))
                })
            })
            .collect();
        for w in work {
            match w.join() {
                Ok((d, Ok(v))) => {
                    volumes.insert(d, v);
                }
                Ok((_, Err(e))) => errors.push(e),
                Err(_) => errors.push(t!("Einlesen abgebrochen", "Reading was interrupted").into()),
            }
        }
    });
    errors
}

fn answer(volumes: &HashMap<char, Volume>, req: &Request, errors: Vec<String>, ctx: &eframe::egui::Context) {
    let started = Instant::now();
    let matcher = Matcher::new(&req.text);
    let searched: Vec<(char, &Index)> = if test_root().is_some() {
        volumes.iter().map(|(d, v)| (*d, &v.index)).collect()
    } else {
        req.drives.iter().filter_map(|d| volumes.get(d).map(|v| (*d, &v.index))).collect()
    };
    if searched.is_empty() {
        let _ = req.tx.send(SearchMsg::Error(errors.join("\n")));
        return;
    }
    let mut hidden = 0;
    let mut found: Vec<(u32, usize, u32)> = Vec::new();
    for (v, (_, index)) in searched.iter().enumerate() {
        let h = index.search(&matcher, req.show_hidden, &req.cancel);
        hidden += h.hidden;
        found.extend(h.found.into_iter().map(|(rank, id)| (rank, v, id)));
    }
    if req.cancel.load(Ordering::Relaxed) {
        return;
    }
    let total = found.len();
    if total > LIMIT {
        found.select_nth_unstable(LIMIT);
        found.truncate(LIMIT);
    }
    let mut best: Vec<(u32, String, String)> = found
        .into_iter()
        .filter_map(|(rank, v, id)| {
            let (letter, index) = searched[v];
            Some((rank, index.name(&index.nodes[id as usize]).to_string(), index.folder(letter, id)?))
        })
        .collect();
    best.sort();
    let took = started.elapsed();

    let mut note = if total > LIMIT { tf!("{} von {} Treffern", "{} of {} matches", thousands(LIMIT), thousands(total)) } else { tf!("{} Treffer", "{} matches", thousands(total)) };
    note.push_str(&format!(" in {} ms", took.as_millis().max(1)));
    if hidden > 0 {
        note.push_str(&tf!(" · {} versteckte ausgeblendet", " · {} hidden files not shown", thousands(hidden)));
    }
    for e in &errors {
        note.push_str(&format!(" · {e}"));
    }
    let _ = req.tx.send(SearchMsg::Note(note));
    // Größe und Datum stehen nicht im Verzeichnis, nur für Angezeigtes nachsehen.
    for part in best.chunks(200) {
        if req.cancel.load(Ordering::Relaxed) {
            return;
        }
        let batch = part.iter().filter_map(|(_, name, folder)| {
            let path = Path::new(folder).join(name);
            let meta = path.symlink_metadata().ok()?;
            let mut e = Entry::from_path_meta(path, name.clone(), &meta);
            e.parent_str = folder.clone();
            Some(e)
        });
        let _ = req.tx.send(SearchMsg::Batch(batch.collect()));
        ctx.request_repaint();
    }
}

/// 1234567 → „1.234.567“
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(if crate::lang::english() { ',' } else { '.' });
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Baut einen Eintrag so, wie Windows ihn liefert.
    fn raw(id: u64, parent: u64, reason: u32, attrs: u32, name: &str) -> Vec<u8> {
        let n: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let len = (60 + n.len()).next_multiple_of(8);
        let mut b = vec![0u8; len];
        b[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        b[4..6].copy_from_slice(&2u16.to_le_bytes());
        b[8..16].copy_from_slice(&(id | 7 << 48).to_le_bytes());
        b[16..24].copy_from_slice(&(parent | 5 << 48).to_le_bytes());
        b[40..44].copy_from_slice(&reason.to_le_bytes());
        b[52..56].copy_from_slice(&attrs.to_le_bytes());
        b[56..58].copy_from_slice(&(n.len() as u16).to_le_bytes());
        b[58..60].copy_from_slice(&60u16.to_le_bytes());
        b[60..60 + n.len()].copy_from_slice(&n);
        b
    }

    fn feed(index: &mut Index, recs: &[Vec<u8>]) {
        let mut buf = 42u64.to_le_bytes().to_vec();
        buf.extend(recs.concat());
        let (next, r) = records(&buf);
        assert_eq!((next, r.len()), (42, recs.len()));
        apply(index, &r);
    }

    fn find(index: &Index, text: &str, hidden: bool) -> Vec<String> {
        let mut h = index.search(&Matcher::new(text), hidden, &AtomicBool::new(false)).found;
        h.sort();
        h.iter().map(|(_, id)| format!("{}|{}", index.folder('C', *id).unwrap(), index.name(&index.nodes[*id as usize]))).collect()
    }

    #[test]
    fn finds_and_follows_changes() {
        let mut ix = Index::default();
        feed(
            &mut ix,
            &[
                // Kinder dürfen vor ihrem Ordner kommen
                raw(50, 40, 0, 0, "Übersicht 2024.PDF"),
                raw(40, 5, 0, 0x10, "Büro"),
                raw(41, 5, 0, 0x12, "Geheim"),
                raw(51, 41, 0, 0, "übersicht.txt"),
                raw(52, 40, 0, 0, "Alte Übersicht.pdf"),
                raw(60, 999, 0, 0, "Übersicht verwaist.pdf"),
            ],
        );
        assert_eq!(find(&ix, "übersicht", false), [r"C:\Büro|Übersicht 2024.PDF", r"C:\Büro|Alte Übersicht.pdf"]);
        // Genauer Name zuerst, versteckter Ordner nur auf Wunsch
        assert_eq!(find(&ix, "ÜBERSICHT", true)[0], r"C:\Geheim|übersicht.txt");
        assert_eq!(find(&ix, "pdf 2024", false).len(), 1);
        assert_eq!(find(&ix, "*.pdf", false).len(), 2);
        assert_eq!(find(&ix, "büro", false), [r"C:\|Büro"]);

        // Ordner umbenannt, Datei verschoben, gelöscht, Nummer neu vergeben
        feed(
            &mut ix,
            &[
                raw(40, 5, USN_REASON_RENAME_NEW_NAME, 0x10, "Archiv"),
                raw(52, 5, USN_REASON_RENAME_NEW_NAME, 0, "Alte Übersicht.pdf"),
                raw(50, 40, USN_REASON_FILE_DELETE, 0, "Übersicht 2024.PDF"),
                raw(50, 40, USN_REASON_FILE_CREATE, 0, "neu.pdf"),
            ],
        );
        assert_eq!(find(&ix, "übersicht", false), [r"C:\|Alte Übersicht.pdf"]);
        assert_eq!(find(&ix, "neu", false), [r"C:\Archiv|neu.pdf"]);
    }

    #[test]
    fn broken_data_is_harmless() {
        let mut r = raw(9, 5, 0, 0, "abc");
        r[56] = 250; // Name länger als der Eintrag
        assert!(records(&[vec![0; 8], r.clone()].concat()).1.is_empty());
        r[0] = 0; // Länge 0 darf keine Endlosschleife geben
        assert!(records(&[vec![0; 8], r].concat()).1.is_empty());
        assert!(records(&[1, 2]).1.is_empty());
        // Ringe in den Elternnummern
        let mut ix = Index::default();
        ix.set(10, 11, "a", false);
        ix.set(11, 10, "b", false);
        assert!(find(&ix, "a", true).is_empty());
    }

    #[test]
    fn compacts_dead_names() {
        let mut ix = Index::default();
        ix.set(20, 5, "Bleibt.txt", true);
        let long = "x".repeat(200);
        for i in 0..90_000 {
            ix.set(21, 5, &format!("{long}{i}"), false);
        }
        ix.compact();
        assert!(ix.pool.len() < 1000 && ix.dead == 0);
        assert_eq!(find(&ix, "bleibt", true), [r"C:\|Bleibt.txt"]);
        assert_eq!(thousands(1234567), "1.234.567");
        assert_eq!(thousands(999), "999");
    }

    /// Am echten Laufwerk; braucht Adminrechte: `cargo test live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_volume() {
        assert!(crate::elevate::is_admin(), "nur mit Adminrechten");
        let dir = std::env::temp_dir().join(format!("ferrofiles_instant_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let letter = dir.to_string_lossy().chars().next().unwrap();
        std::fs::write(dir.join("Vorher_ferro_live.txt"), "x").unwrap();
        let p = Progress { count: Default::default(), ctx: Default::default() };
        let t = Instant::now();
        let mut v = Volume::build(letter, &p).unwrap();
        println!("{} Einträge in {:?}, Journal {:?}, {} MB Namen", p.count.load(Ordering::Relaxed), t.elapsed(), v.journal, v.index.pool.len() >> 20);
        let look = |v: &Volume, q: &str| {
            let t = Instant::now();
            let h = v.index.search(&Matcher::new(q), true, &AtomicBool::new(false)).found;
            let r: Vec<PathBuf> = h.iter().take(50_000).map(|(_, id)| Path::new(&v.index.folder(letter, *id).unwrap()).join(v.index.name(&v.index.nodes[*id as usize]))).collect();
            println!("„{q}“: {} Treffer in {:?}", h.len(), t.elapsed());
            r
        };
        // 8.3-Namen im Temp-Pfad (z. B. CHRIS~1) auflösen
        let real = PathBuf::from(dir.canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\"));
        assert_eq!(look(&v, "vorher_ferro_live"), [real.join("Vorher_ferro_live.txt")]);

        std::fs::rename(dir.join("Vorher_ferro_live.txt"), dir.join("Nachher_ferro_live.txt")).unwrap();
        std::fs::write(dir.join("Neu_ferro_live.txt"), "x").unwrap();
        let t = Instant::now();
        assert!(v.update(letter), "Journal nicht lesbar");
        println!("Aktualisiert in {:?}", t.elapsed());
        assert_eq!(look(&v, "ferro_live").len(), 2);
        assert_eq!(look(&v, "nachher_ferro_live"), [real.join("Nachher_ferro_live.txt")]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(v.update(letter));
        assert!(look(&v, "ferro_live.txt").is_empty());

        // Stichprobe: Stimmen die Pfade wirklich?
        let hits = look(&v, ".dll");
        let step = (hits.len() / 2000).max(1);
        let sample: Vec<_> = hits.iter().step_by(step).collect();
        let ok = sample.iter().filter(|p| p.symlink_metadata().is_ok()).count();
        println!("Stichprobe .dll: {ok} von {} vorhanden", sample.len());
        assert!(ok * 100 >= sample.len() * 98);
        look(&v, "e");
    }
}
