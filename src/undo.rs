//! Rückgängig (Strg+Z) für Umbenennen, Verschieben, Kopieren, Entpacken,
//! Papierkorb und neue Ordner.
//!
//! Jeder Auftrag protokolliert, was er tatsächlich getan hat ([`Op`]). Beim
//! Rückgängigmachen gilt: nie etwas überschreiben und nie etwas löschen, das
//! seitdem geändert wurde. Kopien wandern in den Papierkorb; wo es keinen gibt
//! (Netzlaufwerke, USB-Sticks), werden sie nur entfernt, wenn das Original noch da ist.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::copy::{Job, Phase, move_no_replace};

/// So viele Schritte merkt sich FerroFiles (nur für die laufende Sitzung).
pub const MAX_STEPS: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `from` heißt bzw. liegt jetzt `to` (auch für einzeln verschobene Dateien).
    Moved { from: PathBuf, to: PathBuf, size: u64 },
    /// Wie `Moved`, hat im Ziel aber eine Datei ersetzt.
    MovedOver { from: PathBuf, to: PathBuf },
    /// Beim Verschieben entfernter, leerer Quellordner.
    RemovedDir(PathBuf),
    /// Neu angelegte Datei samt Stand direkt danach.
    Created { path: PathBuf, stamp: Stamp, origin: PathBuf, from_archive: bool },
    CreatedDir(PathBuf),
    /// Eine vorhandene Datei wurde ersetzt; ihr alter Inhalt ist weg.
    Overwritten,
    /// Im Papierkorb; `start`/`end` = Zeitfenster des Löschens (Unix-Sekunden).
    Trashed { path: PathBuf, real: PathBuf, start: i64, end: i64 },
}

/// Größe und Änderungszeit, um spätere Änderungen zu erkennen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Stamp {
    pub fn of(m: &std::fs::Metadata) -> Self {
        Stamp { size: m.len(), modified: m.modified().ok() }
    }

    /// FAT speichert Zeiten nur auf 2 Sekunden genau.
    fn same(&self, other: &Stamp) -> bool {
        let close = match (self.modified, other.modified) {
            (Some(a), Some(b)) => a.duration_since(b).unwrap_or_else(|e| e.duration()) <= Duration::from_secs(2),
            _ => false,
        };
        self.size == other.size && close
    }
}

/// Ein Schritt im Verlauf.
pub struct Step {
    pub title: String,
    pub ops: Vec<Op>,
}

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Pfad, unter dem der Papierkorb das Element führt (Ordner aufgelöst, z. B.
/// bei Junctions). Vor dem Löschen aufrufen.
pub fn real_path(p: &Path) -> PathBuf {
    let Some((parent, name)) = p.parent().zip(p.file_name()) else { return p.to_path_buf() };
    let Ok(c) = std::fs::canonicalize(parent) else { return p.to_path_buf() };
    let s = c.to_string_lossy();
    let plain = if let Some(r) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{r}")
    } else {
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
    };
    PathBuf::from(plain).join(name)
}

pub fn spawn_undo(job: Arc<Job>, ops: Vec<Op>) {
    std::thread::spawn(move || {
        run(&job, ops, &crate::fsutil::has_no_recycle_bin);
        job.finish();
    });
}

fn depth(p: &Path) -> usize {
    p.components().count()
}

/// Macht `ops` rückgängig. Bei Abbruch landet der Rest in `job.undo`, damit
/// er sich später fortsetzen lässt.
fn run(job: &Job, ops: Vec<Op>, no_bin: &dyn Fn(&Path) -> bool) {
    let mut moved = Vec::new();
    let mut moved_over = Vec::new();
    let mut removed_dirs = Vec::new();
    let mut created = HashMap::new();
    let mut created_dirs = Vec::new();
    let mut trashed = Vec::new();
    let mut overwritten = 0usize;
    let (mut bytes, mut count) = (0, 0);
    for op in ops {
        count += 1;
        match op {
            Op::Moved { from, to, size } => {
                bytes += size;
                moved.push((from, to, size));
            }
            Op::MovedOver { from, to } => {
                overwritten += 1;
                moved_over.push((from, to));
            }
            Op::RemovedDir(p) => removed_dirs.push(p),
            Op::Created { path, stamp, origin, from_archive } => {
                created.insert(path, (stamp, origin, from_archive));
            }
            Op::CreatedDir(p) => created_dirs.push(p),
            Op::Overwritten => overwritten += 1,
            Op::Trashed { path, real, start, end } => trashed.push((path, real, start, end)),
        }
    }
    job.total_files.store(count, Ordering::Relaxed);
    job.total_bytes.store(bytes, Ordering::Relaxed);
    job.set_phase(Phase::Running);
    let tick = |n: usize| {
        job.done_files.fetch_add(n, Ordering::Relaxed);
    };
    let mut rest: Vec<Op> = Vec::new();

    // 1) Entfernte Quellordner wieder anlegen (oberste zuerst).
    removed_dirs.sort_by_key(|p| depth(p));
    for p in removed_dirs {
        if !job.wait_if_paused() {
            rest.push(Op::RemovedDir(p));
            continue;
        }
        if let Err(e) = std::fs::create_dir_all(&p) {
            job.error(tf!("Ordner {}: {e}", "Folder {}: {e}", p.display()));
        }
        tick(1);
    }

    // 2) Verschobenes zurück, letztes zuerst.
    for (from, to, size) in moved.into_iter().rev() {
        if !job.wait_if_paused() {
            rest.push(Op::Moved { from, to, size });
            continue;
        }
        job.set_current(&to.to_string_lossy());
        if let Some(d) = from.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = move_no_replace(job, &to, &from, size) {
            if job.cancelled() {
                rest.push(Op::Moved { from, to, size });
                continue;
            }
            job.error(tf!("{} bleibt, wo es ist: {e}", "{} stays where it is: {e}", to.display()));
        }
        tick(1);
    }

    // 3) Hat im Ziel etwas ersetzt: zurückkopieren und das Ziel behalten,
    //    denn dort läge sonst gar nichts mehr.
    for (from, to) in moved_over {
        if !job.wait_if_paused() {
            rest.push(Op::MovedOver { from, to });
            continue;
        }
        job.set_current(&to.to_string_lossy());
        if from.exists() {
            job.error(tf!("{} existiert schon.", "{} already exists.", from.display()));
        } else if let Err(e) = from.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::copy(&to, &from)) {
            job.error(format!("{}: {e}", to.display()));
        }
        tick(1);
    }

    // 4) Kopien entfernen – aber nur unveränderte.
    let dirset: HashSet<PathBuf> = created_dirs.iter().cloned().collect();
    // Ganz neue Ordner ohne fremde Inhalte am Stück in den Papierkorb.
    for root in &created_dirs {
        if created.is_empty() || job.cancelled() {
            break;
        }
        if root.parent().is_some_and(|p| dirset.contains(p)) || no_bin(root) {
            continue;
        }
        if let Some(files) = untouched_tree(root, &dirset, &created).filter(|f| !f.is_empty()) {
            job.set_current(&root.to_string_lossy());
            match trash::delete(root) {
                Ok(()) => tick(files.len()),
                Err(e) => job.error(format!("{}: {e}", root.display())),
            }
            for f in files {
                created.remove(&f);
            }
        }
    }
    let mut to_bin = Vec::new();
    let mut changed = 0usize;
    for (path, (stamp, origin, from_archive)) in created {
        if !job.wait_if_paused() {
            rest.push(Op::Created { path, stamp, origin, from_archive });
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(&path) else {
            tick(1);
            continue; // schon weg
        };
        if !stamp.same(&Stamp::of(&m)) {
            changed += 1;
            tick(1);
        } else if no_bin(&path) {
            let original_ok = std::fs::metadata(&origin).is_ok_and(|m| from_archive || stamp.same(&Stamp::of(&m)));
            if !original_ok {
                job.error(tf!("{} bleibt erhalten, weil das Original fehlt oder geändert wurde.", "{} is kept because the original is missing or was changed.", path.display()));
            } else if let Err(e) = std::fs::remove_file(&path) {
                job.error(format!("{}: {e}", path.display()));
            }
            tick(1);
        } else {
            to_bin.push(path);
        }
    }
    if !to_bin.is_empty() {
        job.set_current(&tf!("{} Elemente", "{} items", to_bin.len()));
        if let Err(e) = trash::delete_all(&to_bin) {
            job.error(tf!("Papierkorb: {e}", "Recycle Bin: {e}"));
        }
        tick(to_bin.len());
    }
    if changed > 0 {
        job.error(tf!("{changed} Kopie(n) bleiben erhalten, weil sie seitdem geändert wurden.", "{changed} copies are kept because they were changed since then."));
    }

    // 5) Neu angelegte Ordner entfernen, soweit leer (tiefste zuerst).
    created_dirs.sort_by_key(|p| std::cmp::Reverse(depth(p)));
    for p in created_dirs {
        if job.cancelled() {
            rest.push(Op::CreatedDir(p));
            continue;
        }
        // remove_dir löscht nur leere Ordner.
        if std::fs::remove_dir(&p).is_err() && p.exists() {
            job.error(tf!("Ordner {} bleibt, er ist nicht leer.", "Folder {} stays because it is not empty.", p.display()));
        }
        tick(1);
    }

    // 6) Aus dem Papierkorb zurückholen.
    restore(job, trashed, &mut rest, &tick);

    if overwritten > 0 {
        job.error(tf!("{overwritten} ersetzte Datei(en) lassen sich nicht wiederherstellen.", "{overwritten} replaced file(s) can’t be restored."));
    }
    *job.undo.lock().unwrap() = rest;
}

/// Alle Dateien unter `root`, falls dort nur unveränderte, selbst angelegte
/// Dateien und Ordner liegen; sonst `None`.
fn untouched_tree(
    root: &Path,
    dirs: &HashSet<PathBuf>,
    created: &HashMap<PathBuf, (Stamp, PathBuf, bool)>,
) -> Option<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()? {
            let e = e.ok()?;
            let m = e.metadata().ok()?;
            let p = e.path();
            if m.is_dir() {
                if !dirs.contains(&p) {
                    return None;
                }
                stack.push(p);
            } else {
                if !created.get(&p)?.0.same(&Stamp::of(&m)) {
                    return None;
                }
                files.push(p);
            }
        }
    }
    Some(files)
}

type Trashed = (PathBuf, PathBuf, i64, i64);

fn restore(job: &Job, mut items: Vec<Trashed>, rest: &mut Vec<Op>, tick: &dyn Fn(usize)) {
    use trash::os_limited::{list, restore_all};
    if items.is_empty() {
        return;
    }
    let to_op = |(path, real, start, end): Trashed| Op::Trashed { path, real, start, end };
    if job.cancelled() {
        rest.extend(items.into_iter().map(to_op));
        return;
    }
    job.set_current(t!("Papierkorb wird gelesen …", "Reading the Recycle Bin …"));
    let bin = match list() {
        Ok(b) => b,
        Err(e) => {
            job.error(tf!("Papierkorb: {e}", "Recycle Bin: {e}"));
            return;
        }
    };
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let mut by_path: HashMap<String, Vec<trash::TrashItem>> = HashMap::new();
    for it in bin {
        by_path.entry(key(&it.original_path())).or_default().push(it);
    }
    // Oberste zuerst: Ordner müssen vor ihrem Inhalt zurück sein.
    items.sort_by_key(|i| depth(&i.0));
    for group in items.chunk_by(|a, b| depth(&a.0) == depth(&b.0)) {
        if !job.wait_if_paused() {
            rest.extend(group.iter().cloned().map(to_op));
            continue;
        }
        let mut batch = Vec::new();
        for (path, real, start, end) in group {
            // Neuestes Element mit diesem Pfad aus dem Zeitfenster des Löschens.
            let found = [real, path]
                .into_iter()
                .filter_map(|p| by_path.get(&key(p)))
                .flatten()
                .filter(|it| (start - 2..=end + 2).contains(&it.time_deleted))
                .max_by_key(|it| it.time_deleted);
            match found {
                None => job.error(tf!("{} ist nicht mehr im Papierkorb.", "{} is no longer in the Recycle Bin.", path.display())),
                Some(_) if path.symlink_metadata().is_ok() => {
                    job.error(tf!("{} existiert schon, die gelöschte Fassung bleibt im Papierkorb.", "{} already exists, so the deleted version stays in the Recycle Bin.", path.display()))
                }
                Some(it) => {
                    let _ = std::fs::create_dir_all(&it.original_parent);
                    batch.push(it.clone());
                }
            }
        }
        job.set_current(&tf!("{} Elemente", "{} items", batch.len()));
        if !batch.is_empty() && restore_all(batch.clone()).is_err() {
            // Einzeln nachholen, damit ein Problemfall die anderen nicht aufhält.
            for it in batch {
                let p = it.original_path();
                if p.symlink_metadata().is_err() {
                    if let Err(e) = restore_all([it]) {
                        job.error(format!("{}: {e}", p.display()));
                    }
                }
            }
        }
        tick(group.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::{ConflictPolicy, CopyParams, JobKind, run_copy, run_delete};
    use std::fs;

    fn job(kind: JobKind) -> Arc<Job> {
        Job::new(1, kind, "t".into(), None, eframe::egui::Context::default())
    }

    fn setup(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("ferrofiles_undo_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for d in ["quelle/ordner/unter", "quelle/ordner/leer", "ziel"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        fs::write(base.join("quelle/a.txt"), "A").unwrap();
        fs::write(base.join("quelle/ordner/b.txt"), "BB").unwrap();
        fs::write(base.join("quelle/ordner/unter/c.txt"), "CCC").unwrap();
        base
    }

    /// Alle Pfade mit Inhalt, sortiert.
    fn snapshot(root: &Path) -> Vec<(PathBuf, Option<String>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p.clone());
                    out.push((p, None));
                } else {
                    let c = fs::read_to_string(&p).unwrap();
                    out.push((p, Some(c)));
                }
            }
        }
        out.sort();
        out
    }

    fn transfer(base: &Path, mv: bool, policy: Option<ConflictPolicy>) -> Vec<Op> {
        let j = job(if mv { JobKind::Move } else { JobKind::Copy });
        run_copy(
            &j,
            CopyParams {
                sources: vec![base.join("quelle/a.txt"), base.join("quelle/ordner")],
                dest_dir: base.join("ziel"),
                mv,
                threads: 4,
                large_file: 64 << 20,
                preset_policy: policy,
            },
        );
        assert!(j.errors.lock().unwrap().is_empty(), "{:?}", j.errors.lock().unwrap());
        let ops = std::mem::take(&mut *j.undo.lock().unwrap());
        ops
    }

    fn undo(ops: Vec<Op>, remote: bool) -> Vec<String> {
        let j = job(JobKind::Undo);
        run(&j, ops, &|_| remote);
        assert!(j.undo.lock().unwrap().is_empty());
        let e = j.errors.lock().unwrap().clone();
        e
    }

    /// Nur die Einträge dieses Tests aus dem Papierkorb räumen.
    fn purge(base: &Path) {
        let items = trash::os_limited::list().unwrap();
        let _ = trash::os_limited::purge_all(items.into_iter().filter(|i| i.original_path().starts_with(base)));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn move_and_back() {
        let base = setup("move");
        let before = snapshot(&base);
        let ops = transfer(&base, true, None);
        assert_ne!(snapshot(&base), before);
        assert!(undo(ops, false).is_empty());
        assert_eq!(snapshot(&base), before);

        // In einen vorhandenen Ordner einsortiert: Dateien wandern einzeln.
        fs::create_dir_all(base.join("ziel/ordner")).unwrap();
        fs::write(base.join("ziel/ordner/fremd.txt"), "F").unwrap();
        let before = snapshot(&base);
        let ops = transfer(&base, true, None);
        assert!(!base.join("quelle/ordner").exists());
        assert!(undo(ops, false).is_empty());
        assert_eq!(snapshot(&base), before);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn move_never_overwrites() {
        let base = setup("noover");
        let ops = transfer(&base, true, None);
        fs::write(base.join("quelle/a.txt"), "neu").unwrap();
        assert_eq!(undo(ops, false).len(), 1);
        assert_eq!(fs::read_to_string(base.join("quelle/a.txt")).unwrap(), "neu");
        assert_eq!(fs::read_to_string(base.join("ziel/a.txt")).unwrap(), "A");
        assert!(base.join("quelle/ordner/b.txt").exists());

        // Ersetztes Ziel: Quelle kommt zurück, Ziel bleibt, Hinweis erscheint.
        fs::remove_dir_all(&base).unwrap();
        let base = setup("noover");
        fs::write(base.join("ziel/a.txt"), "alt").unwrap();
        let ops = transfer(&base, true, Some(ConflictPolicy::Overwrite));
        assert_eq!(undo(ops, false).len(), 1);
        assert_eq!(fs::read_to_string(base.join("quelle/a.txt")).unwrap(), "A");
        assert!(base.join("ziel/a.txt").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn copy_and_back() {
        let base = setup("copy");
        let before = snapshot(&base);
        for remote in [false, true] {
            let ops = transfer(&base, false, None);
            assert!(base.join("ziel/ordner/unter/c.txt").exists());
            assert_eq!(undo(ops, remote), Vec::<String>::new());
            assert_eq!(snapshot(&base), before);
        }

        // Geänderte Kopien und fremde Dateien bleiben.
        let ops = transfer(&base, false, None);
        fs::write(base.join("ziel/ordner/b.txt"), "bearbeitet").unwrap();
        fs::write(base.join("ziel/ordner/unter/neu.txt"), "N").unwrap();
        assert!(!undo(ops, false).is_empty());
        assert_eq!(fs::read_to_string(base.join("ziel/ordner/b.txt")).unwrap(), "bearbeitet");
        assert!(base.join("ziel/ordner/unter/neu.txt").exists());
        assert!(!base.join("ziel/a.txt").exists());
        assert!(!base.join("ziel/ordner/unter/c.txt").exists());
        assert!(!base.join("ziel/ordner/leer").exists());

        // Netzlaufwerk ohne Original: Kopie bleibt.
        fs::remove_dir_all(base.join("ziel")).unwrap();
        fs::create_dir(base.join("ziel")).unwrap();
        let ops = transfer(&base, false, None);
        fs::remove_file(base.join("quelle/a.txt")).unwrap();
        assert!(!undo(ops, true).is_empty());
        assert!(base.join("ziel/a.txt").exists());

        // Beim Kopieren Ersetztes wird gemeldet, nicht gelöscht.
        fs::write(base.join("quelle/a.txt"), "A2").unwrap();
        let ops = transfer(&base, false, Some(ConflictPolicy::Overwrite));
        assert_eq!(undo(ops, false).len(), 1);
        assert_eq!(fs::read_to_string(base.join("ziel/a.txt")).unwrap(), "A2");
        purge(&base);
    }

    #[test]
    fn recycle_and_restore() {
        let base = setup("bin");
        let before = snapshot(&base);
        let paths = vec![base.join("quelle/a.txt"), base.join("quelle/ordner")];
        let trash_it = || {
            let j = job(JobKind::Recycle);
            run_delete(&j, &paths, false);
            assert!(j.errors.lock().unwrap().is_empty(), "{:?}", j.errors.lock().unwrap());
            let ops = std::mem::take(&mut *j.undo.lock().unwrap());
            ops
        };
        let ops = trash_it();
        assert_eq!(ops.len(), 2);
        assert!(!paths[1].exists());
        assert_eq!(undo(ops, false), Vec::<String>::new());
        assert_eq!(snapshot(&base), before);

        // Inzwischen neu angelegt: nicht überschreiben.
        let ops = trash_it();
        fs::write(&paths[0], "neu").unwrap();
        assert_eq!(undo(ops, false).len(), 1);
        assert_eq!(fs::read_to_string(&paths[0]).unwrap(), "neu");
        assert!(paths[1].join("unter/c.txt").exists());
        purge(&base);
    }

    #[test]
    fn extract_and_back() {
        use std::io::Write;
        let base = setup("zip");
        let archive = base.join("quelle/x.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for (n, c) in [("neu/tief/d.txt", "D"), ("oben.txt", "O")] {
            z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(c.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let before = snapshot(&base.join("ziel"));
        for remote in [false, true] {
            let index = Arc::new(crate::archive::read_index(&archive).unwrap());
            let j = job(JobKind::Extract);
            crate::archive::spawn_extract(Arc::clone(&j), archive.clone(), index, String::new(), vec!["neu".into(), "oben.txt".into()], base.join("ziel"), 4);
            while !j.is_finished() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(fs::read_to_string(base.join("ziel/neu/tief/d.txt")).unwrap(), "D");
            let ops = std::mem::take(&mut *j.undo.lock().unwrap());
            assert_eq!(undo(ops, remote), Vec::<String>::new());
            assert_eq!(snapshot(&base.join("ziel")), before);
        }
        purge(&base);
    }

    /// Gleichnamige Quellen aus verschiedenen Ordnern (z. B. Suchergebnisse).
    #[test]
    fn same_names_never_replace_each_other() {
        for (mv, existing, policy) in [
            (false, false, None),
            (true, false, None),
            (false, true, Some(ConflictPolicy::Overwrite)),
            (true, true, Some(ConflictPolicy::Overwrite)),
            (false, true, Some(ConflictPolicy::KeepBoth)),
            (true, true, Some(ConflictPolicy::KeepBoth)),
        ] {
            let base = setup("twins");
            let mut sources = Vec::new();
            for (d, name) in [("x", "Bild.txt"), ("y", "bild.txt"), ("z", "Bild.txt")] {
                fs::create_dir_all(base.join(d).join("Album")).unwrap();
                fs::write(base.join(d).join(name), d).unwrap();
                fs::write(base.join(d).join("Album/in.txt"), format!("album {d}")).unwrap();
                sources.extend([base.join(d).join(name), base.join(d).join("Album")]);
            }
            if existing {
                fs::write(base.join("ziel/Bild.txt"), "alt").unwrap();
            }
            let before = snapshot(&base);
            let j = job(JobKind::Copy);
            run_copy(&j, CopyParams { sources, dest_dir: base.join("ziel"), mv, threads: 8, large_file: 64 << 20, preset_policy: policy });
            let case = format!("mv={mv} vorhanden={existing} {policy:?}");
            assert!(j.errors.lock().unwrap().is_empty(), "{case}: {:?}", j.errors.lock().unwrap());
            let mut got: Vec<String> = snapshot(&base.join("ziel")).into_iter().filter_map(|(_, c)| c).collect();
            got.sort();
            let mut want = vec!["album x", "album y", "album z"];
            if policy == Some(ConflictPolicy::KeepBoth) {
                want.push("alt");
            }
            want.extend(["x", "y", "z"]);
            assert_eq!(got, want, "{case}");

            let ops = std::mem::take(&mut *j.undo.lock().unwrap());
            let replaced = policy == Some(ConflictPolicy::Overwrite);
            assert_eq!(undo(ops, true).len(), replaced as usize, "{case}");
            if !replaced {
                assert_eq!(snapshot(&base), before, "{case}");
            }
            fs::remove_dir_all(&base).unwrap();
        }
    }

    #[test]
    fn cancel_keeps_rest() {
        let base = setup("cancel");
        let before = snapshot(&base);
        let ops = transfer(&base, true, None);
        let j = job(JobKind::Undo);
        j.request_cancel();
        run(&j, ops, &|_| false);
        let rest = std::mem::take(&mut *j.undo.lock().unwrap());
        assert_eq!(rest.len(), 2);
        assert!(undo(rest, false).is_empty());
        assert_eq!(snapshot(&base), before);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn rename_is_safe() {
        let base = setup("rename");
        let (a, b) = (base.join("quelle/a.txt"), base.join("quelle/b.txt"));
        fs::write(&b, "B").unwrap();
        let j = job(JobKind::Undo);
        assert!(move_no_replace(&j, &a, &b, 0).is_err());
        assert_eq!(fs::read_to_string(&b).unwrap(), "B");
        // Nur Groß-/Kleinschreibung ändern klappt trotzdem.
        let upper = base.join("quelle/A.TXT");
        move_no_replace(&j, &a, &upper, 0).unwrap();
        assert!(undo(vec![Op::Moved { from: a.clone(), to: upper, size: 0 }], false).is_empty());
        assert!(fs::read_dir(base.join("quelle")).unwrap().flatten().any(|e| e.file_name() == "a.txt"));
        fs::remove_dir_all(&base).unwrap();
    }
}
