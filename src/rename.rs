//! Mehrere Dateien auf einmal umbenennen: Suchen und Ersetzen oder neue Namen
//! nach Vorlage, mit Vorschau. Überschreibt nie etwas, auch nicht beim
//! Tauschen von Namen (a ↔ b) oder Verschieben einer Nummerierung.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use eframe::egui::{self, Key, RichText};

use crate::copy::{Job, Phase, move_no_replace, path_key};
use crate::fsutil::Entry;
use crate::theme;
use crate::undo::Op;

#[derive(Clone)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub modified: Option<SystemTime>,
}

impl From<&Entry> for Item {
    fn from(e: &Entry) -> Self {
        Item { path: e.path.clone(), name: e.name.clone(), is_dir: e.is_dir, modified: e.modified }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Replace,
    Template,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Case {
    Keep,
    Lower,
    Upper,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Rules {
    pub mode: Mode,
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    /// Platzhalter: `{name}`, `{nr}`, `{datum}`
    pub template: String,
    pub start: u32,
    pub digits: usize,
    pub case: Case,
    /// Regeln auch auf die Dateiendung anwenden.
    pub with_ext: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            mode: Mode::Replace,
            find: String::new(),
            replace: String::new(),
            match_case: false,
            template: "{name} {nr}".into(),
            start: 1,
            digits: 2,
            case: Case::Keep,
            with_ext: false,
        }
    }
}

pub struct Row {
    pub new: String,
    pub problem: Option<&'static str>,
}

fn split_ext(name: &str, is_dir: bool) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => name.split_at(i),
        _ => (name, ""),
    }
}

/// Ersetzt alle Vorkommen, auf Wunsch ohne Rücksicht auf Groß-/Kleinschreibung.
fn replace_all(text: &str, find: &str, with: &str, match_case: bool) -> String {
    if find.is_empty() {
        return text.to_string();
    }
    if match_case {
        return text.replace(find, with);
    }
    let needle: Vec<char> = find.chars().collect();
    let hay: Vec<char> = text.chars().collect();
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let mut out = String::new();
    let mut i = 0;
    while i < hay.len() {
        if hay[i..].len() >= needle.len() && hay[i..].iter().zip(&needle).all(|(a, b)| same(*a, *b)) {
            out.push_str(with);
            i += needle.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

fn new_name(item: &Item, index: usize, r: &Rules) -> String {
    let (stem, ext) = if r.with_ext { (item.name.as_str(), "") } else { split_ext(&item.name, item.is_dir) };
    let s = match r.mode {
        Mode::Replace => replace_all(stem, &r.find, &r.replace, r.match_case),
        Mode::Template => {
            let nr = format!("{:0w$}", r.start as u64 + index as u64, w = r.digits);
            let date = item
                .modified
                .and_then(|t| jiff::Timestamp::try_from(t).ok())
                .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d").to_string())
                .unwrap_or_default();
            // {name} zuletzt: Der alte Name darf selbst Klammern enthalten.
            r.template.replace("{nr}", &nr).replace("{datum}", &date).replace("{date}", &date).replace("{name}", stem)
        }
    };
    let s = match r.case {
        Case::Keep => s,
        Case::Lower => s.to_lowercase(),
        Case::Upper => s.to_uppercase(),
    };
    s + ext
}

/// Warum Windows diesen Namen nicht annimmt oder stillschweigend ändern würde.
fn invalid(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() || name.chars().all(|c| c == '.') {
        return Some(t!("Leerer Name", "Empty name"));
    }
    if name.chars().any(|c| (c as u32) < 32 || r#"<>:"/\|?*"#.contains(c)) {
        return Some(t!("Unzulässiges Zeichen", "Character not allowed"));
    }
    if name.ends_with(['.', ' ']) || name.starts_with(' ') {
        return Some(t!("Leerzeichen oder Punkt am Rand", "Space or period at the start or end"));
    }
    if name.encode_utf16().count() > 255 {
        return Some(t!("Name zu lang", "Name too long"));
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n != "0" && n.as_bytes()[0].is_ascii_digit()));
    if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) {
        return Some(t!("Von Windows reservierter Name", "Name reserved by Windows"));
    }
    None
}

/// Neue Namen samt Problemen. `existing`: Schlüssel aller bekannten Pfade.
pub fn plan(items: &[Item], existing: &HashSet<String>, rules: &Rules) -> Vec<Row> {
    let names: Vec<String> = items.iter().enumerate().map(|(i, it)| new_name(it, i, rules)).collect();
    let keys: Vec<String> = items.iter().zip(&names).map(|(it, n)| path_key(&it.path.with_file_name(n))).collect();
    let own: HashSet<String> = items.iter().map(|i| path_key(&i.path)).collect();
    let mut count: HashMap<&str, usize> = HashMap::new();
    for k in &keys {
        *count.entry(k).or_default() += 1;
    }
    let problems: Vec<Option<&'static str>> = items
        .iter()
        .zip(&names)
        .zip(&keys)
        .map(|((it, n), k)| {
            // Unveränderte Namen gelten, wie sie sind.
            let bad = if *n == it.name { None } else { invalid(n) };
            bad.or_else(|| (count[k.as_str()] > 1).then_some(t!("Name kommt doppelt vor", "Duplicate name")))
                .or_else(|| (!own.contains(k) && existing.contains(k)).then_some(t!("Gibt es schon", "Already exists")))
        })
        .collect();
    names.into_iter().zip(problems).map(|(new, problem)| Row { new, problem }).collect()
}

pub fn spawn(job: Arc<Job>, pairs: Vec<(PathBuf, PathBuf)>) {
    std::thread::spawn(move || {
        run(&job, pairs);
        job.finish();
    });
}

/// Benennt um und protokolliert jeden Schritt für Rückgängig.
fn run(job: &Job, mut pairs: Vec<(PathBuf, PathBuf)>) {
    job.total_files.store(pairs.len(), Ordering::Relaxed);
    job.set_phase(Phase::Running);
    let depth = |p: &Path| p.components().count();
    // Tiefste zuerst: Sonst stimmt nach dem Ordner der Pfad des Inhalts nicht mehr.
    pairs.sort_by_key(|(from, _)| std::cmp::Reverse(depth(from)));
    for group in pairs.chunk_by(|a, b| depth(&a.0) == depth(&b.0)) {
        if !run_level(job, group) {
            return;
        }
    }
}

/// Elemente derselben Tiefe. Wer auf den alten Namen eines anderen wartet,
/// kommt erst dran, wenn der frei ist. `false` = abgebrochen.
fn run_level(job: &Job, pairs: &[(PathBuf, PathBuf)]) -> bool {
    let source: HashMap<String, usize> = pairs.iter().enumerate().map(|(i, (from, _))| (path_key(from), i)).collect();
    // Wer will den Namen haben, den Element i gerade belegt?
    let mut waiting: HashMap<usize, usize> = HashMap::new();
    let mut ready = Vec::new();
    for (i, (_, to)) in pairs.iter().enumerate() {
        match source.get(&path_key(to)) {
            Some(&j) if j != i => {
                waiting.insert(j, i);
            }
            _ => ready.push(i),
        }
    }
    ready.reverse();
    let mut done = vec![false; pairs.len()];
    let step = |from: &Path, to: &Path| -> bool {
        job.set_current(&from.to_string_lossy());
        match move_no_replace(job, from, to, 0) {
            Ok(()) => {
                job.log(Op::Moved { from: from.to_path_buf(), to: to.to_path_buf(), size: 0 });
                true
            }
            Err(e) => {
                job.error(format!("{}: {e}", from.display()));
                false
            }
        }
    };
    let finish = |i: usize, done: &mut Vec<bool>, ready: &mut Vec<usize>| {
        done[i] = true;
        job.done_files.fetch_add(1, Ordering::Relaxed);
        if let Some(&next) = waiting.get(&i) {
            if !done[next] {
                ready.push(next);
            }
        }
    };
    while let Some(i) = ready.pop() {
        if !job.wait_if_paused() {
            return false;
        }
        step(&pairs[i].0, &pairs[i].1);
        finish(i, &mut done, &mut ready);
    }
    // Übrig sind nur Ringe (a → b → a): einen über einen Zwischennamen lösen.
    for first in 0..pairs.len() {
        if done[first] {
            continue;
        }
        if !job.wait_if_paused() {
            return false;
        }
        let (from, to) = &pairs[first];
        let Some(tmp) = (0..1000).map(|n| from.with_file_name(format!("~ferrofiles-{}-{n}.tmp", std::process::id()))).find(|t| t.symlink_metadata().is_err()) else {
            return true;
        };
        let parked = step(from, &tmp);
        // Den Ring immer ganz zu Ende führen, damit kein Zwischenname übrig bleibt.
        let mut i = first;
        while let Some(&next) = waiting.get(&i).filter(|n| **n != first) {
            step(&pairs[next].0, &pairs[next].1);
            done[next] = true;
            job.done_files.fetch_add(1, Ordering::Relaxed);
            i = next;
        }
        if parked && !step(&tmp, to) {
            // Ziel blockiert: zurück zum alten Namen, falls der noch frei ist.
            step(&tmp, from);
        }
        done[first] = true;
        job.done_files.fetch_add(1, Ordering::Relaxed);
    }
    true
}

// ---------------------------------------------------------------------------
// Dialog
// ---------------------------------------------------------------------------

pub enum Choice {
    Cancel,
    Run(Vec<(PathBuf, PathBuf)>),
}

pub struct Dialog {
    items: Vec<Item>,
    existing: HashSet<String>,
    rules: Rules,
    /// Regeln, für die `rows` gilt
    planned: Option<Rules>,
    rows: Vec<Row>,
    /// Modus, dessen Textfeld schon den Fokus bekommen hat
    focused: Option<Mode>,
}

impl Dialog {
    pub fn new(items: Vec<Item>, others: impl Iterator<Item = PathBuf>) -> Self {
        Dialog {
            items,
            existing: others.map(|p| path_key(&p)).collect(),
            rules: Rules::default(),
            planned: None,
            rows: Vec::new(),
            focused: None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<Choice> {
        let mut choice = None;
        ui.heading(tf!("{} Elemente umbenennen", "Rename {} items", self.items.len()));
        ui.add_space(4.0);
        let r = &mut self.rules;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut r.mode, Mode::Replace, t!("Suchen und ersetzen", "Find and replace"));
            ui.selectable_value(&mut r.mode, Mode::Template, t!("Neue Namen und Nummern", "New names and numbers"));
        });
        let focus = self.focused.replace(r.mode) != Some(r.mode);
        ui.add_space(4.0);
        match r.mode {
            Mode::Replace => {
                egui::Grid::new("rename_replace").num_columns(2).show(ui, |ui| {
                    ui.label(t!("Suchen", "Find"));
                    let te = ui.add(egui::TextEdit::singleline(&mut r.find).desired_width(380.0));
                    if focus {
                        te.request_focus();
                    }
                    ui.end_row();
                    ui.label(t!("Ersetzen durch", "Replace with"));
                    ui.add(egui::TextEdit::singleline(&mut r.replace).hint_text(t!("leer = entfernen", "empty = remove")).desired_width(380.0));
                    ui.end_row();
                });
                ui.checkbox(&mut r.match_case, t!("Groß-/Kleinschreibung beachten", "Match case"));
            }
            Mode::Template => {
                ui.horizontal(|ui| {
                    ui.label(t!("Vorlage", "Template"));
                    let te = ui.add(egui::TextEdit::singleline(&mut r.template).desired_width(300.0));
                    if focus {
                        te.request_focus();
                    }
                    for (tag, tip) in [("{name}", t!("Bisheriger Name", "Current name")), ("{nr}", t!("Laufende Nummer", "Running number")), (t!("{datum}", "{date}"), t!("Änderungsdatum, z. B. 2026-12-31", "Date modified, e.g. 2026-12-31"))] {
                        if ui.small_button(tag).on_hover_text(tip).clicked() {
                            r.template.push_str(tag);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(t!("Nummern ab", "Numbers from"));
                    ui.add(egui::DragValue::new(&mut r.start));
                    ui.label(t!("Stellen", "Digits"));
                    ui.add(egui::DragValue::new(&mut r.digits).range(1..=9));
                    ui.label(RichText::new(t!("in der Reihenfolge der Liste", "in list order")).weak());
                });
            }
        }
        ui.horizontal(|ui| {
            ui.label(t!("Schreibweise", "Letter case"));
            ui.selectable_value(&mut r.case, Case::Keep, t!("unverändert", "unchanged"));
            ui.selectable_value(&mut r.case, Case::Lower, t!("klein", "lower case"));
            ui.selectable_value(&mut r.case, Case::Upper, t!("GROSS", "UPPER CASE"));
            ui.separator();
            ui.checkbox(&mut r.with_ext, t!("auch Dateiendung ändern", "change extension too"));
        });

        if self.planned.as_ref() != Some(&self.rules) {
            self.rows = plan(&self.items, &self.existing, &self.rules);
            self.planned = Some(self.rules.clone());
        }
        let problems = self.rows.iter().filter(|r| r.problem.is_some()).count();
        let changed = self.rows.iter().zip(&self.items).filter(|(r, i)| r.new != i.name).count();

        ui.add_space(4.0);
        ui.separator();
        let row_h = 20.0;
        egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show_rows(ui, row_h, self.items.len(), |ui, range| {
            let half = (ui.available_width() / 2.0 - 12.0).max(80.0);
            for (it, row) in self.items[range.clone()].iter().zip(&self.rows[range]) {
                ui.horizontal(|ui| {
                    ui.set_height(row_h);
                    let cell = |ui: &mut egui::Ui, text: RichText, tip: &str| {
                        ui.allocate_ui_with_layout(egui::vec2(half, row_h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_min_width(half);
                            ui.add(egui::Label::new(text).selectable(false).truncate()).on_hover_text(tip);
                        });
                    };
                    cell(ui, RichText::new(&it.name).weak(), &it.name);
                    match row.problem {
                        Some(p) => cell(ui, RichText::new(format!("{} – {p}", row.new)).color(theme::RED), p),
                        None if row.new == it.name => cell(ui, RichText::new(t!("unverändert", "unchanged")).weak().italics(), &it.name),
                        None => cell(ui, RichText::new(&row.new).strong(), &row.new),
                    }
                });
            }
        });
        ui.separator();
        if problems > 0 {
            ui.label(RichText::new(tf!("{problems} Name(n) sind so nicht möglich (rot).", "{problems} name(s) are not possible like this (red).")).color(theme::RED));
        }
        ui.horizontal(|ui| {
            let ok = problems == 0 && changed > 0;
            let run = ui.add_enabled(ok, egui::Button::new(tf!("{changed} umbenennen", "Rename {changed}"))).clicked();
            if run || (ok && ui.input(|i| i.key_pressed(Key::Enter))) {
                let pairs = self.items.iter().zip(&self.rows).filter(|(i, r)| r.new != i.name);
                choice = Some(Choice::Run(pairs.map(|(i, r)| (i.path.clone(), i.path.with_file_name(&r.new))).collect()));
            }
            if ui.button(t!("Abbrechen", "Cancel")).clicked() {
                choice = Some(Choice::Cancel);
            }
            ui.label(RichText::new(t!("Strg+Z macht es rückgängig", "Ctrl+Z undoes this")).small().weak());
        });
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::JobKind;
    use std::fs;

    fn item(name: &str, is_dir: bool) -> Item {
        Item { path: Path::new(r"C:\x").join(name), name: name.into(), is_dir, modified: None }
    }

    fn names(items: &[Item], r: &Rules) -> Vec<String> {
        plan(items, &HashSet::new(), r).into_iter().map(|r| r.new).collect()
    }

    #[test]
    fn rules() {
        let items = [item("Urlaub.JPG", false), item("urlaub.neu", true), item(".gitignore", false)];
        let r = Rules { find: "URLAUB".into(), replace: "Meer".into(), ..Default::default() };
        assert_eq!(names(&items, &r), ["Meer.JPG", "Meer.neu", ".gitignore"]);
        let r = Rules { match_case: true, ..r };
        assert_eq!(names(&items, &r), ["Urlaub.JPG", "urlaub.neu", ".gitignore"]);
        let r = Rules { mode: Mode::Template, template: "Bild {nr}_{name}".into(), start: 9, digits: 3, ..Default::default() };
        assert_eq!(names(&items, &r), ["Bild 009_Urlaub.JPG", "Bild 010_urlaub.neu", "Bild 011_.gitignore"]);
        // Ordner haben keine Endung; „{nr}“ im alten Namen bleibt stehen.
        let r = Rules { case: Case::Lower, with_ext: true, ..Default::default() };
        assert_eq!(names(&items[..1], &r), ["urlaub.jpg"]);
        let r = Rules { mode: Mode::Template, template: "{name}".into(), ..Default::default() };
        assert_eq!(names(&[item("a{nr}.txt", false)], &r), ["a{nr}.txt"]);
        assert_eq!(replace_all("ÄäÄ", "ä", "x", false), "xxx");
    }

    #[test]
    fn problems() {
        let items = [item("a.txt", false), item("b.txt", false)];
        let check = |replace: &str, existing: &[&str]| {
            let ex = existing.iter().map(|n| path_key(&Path::new(r"C:\x").join(n))).collect();
            let r = Rules { find: "a".into(), replace: replace.into(), ..Default::default() };
            plan(&items, &ex, &r)[0].problem
        };
        assert_eq!(check("c", &["a.txt", "b.txt"]), None);
        assert_eq!(check("A", &["a.txt"]), None);
        assert_eq!(check("B", &[]), Some("Name kommt doppelt vor"));
        assert_eq!(check("c", &["C.TXT"]), Some("Gibt es schon"));
        assert_eq!(check("a:b", &[]), Some("Unzulässiges Zeichen"));
        assert_eq!(check("nul", &[]), Some("Von Windows reservierter Name"));
        assert_eq!(check("com1", &[]), Some("Von Windows reservierter Name"));
        assert_eq!(check("com10", &[]), None);
        assert!(invalid("abc ").is_some() && invalid("abc.").is_some() && invalid("").is_some());
    }

    fn setup(name: &str, files: &[&str]) -> PathBuf {
        let base = std::env::temp_dir().join(format!("ferrofiles_rename_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for f in files {
            let p = base.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, f).unwrap();
        }
        base
    }

    fn rename(base: &Path, pairs: &[(&str, &str)]) -> Arc<Job> {
        let j = Job::new(1, JobKind::Rename, "t".into(), None, egui::Context::default());
        run(&j, pairs.iter().map(|(a, b)| (base.join(a), base.join(b))).collect());
        j
    }

    /// Pfad = Inhalt (der ursprüngliche Name).
    fn check(base: &Path, want: &[(&str, &str)]) {
        for (p, c) in want {
            assert_eq!(fs::read_to_string(base.join(p)).unwrap(), *c, "{p}");
        }
        let left = fs::read_dir(base).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with('~'));
        assert!(!left, "Zwischenname übrig");
    }

    fn undo(j: &Job) {
        let ops = std::mem::take(&mut *j.undo.lock().unwrap());
        let u = Job::new(2, JobKind::Undo, "t".into(), None, egui::Context::default());
        crate::undo::spawn_undo(Arc::clone(&u), ops);
        while !u.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(u.errors.lock().unwrap().is_empty(), "{:?}", u.errors.lock().unwrap());
    }

    #[test]
    fn chains_rings_and_nesting() {
        let files = ["1", "2", "3", "a", "b", "c", "o/drin"];
        let orig = files.map(|f| (f, f));
        let base = setup("ringe", &files);
        let j = rename(
            &base,
            // Kette, Ring, nur Groß-/Kleinschreibung, Ordner samt Inhalt
            &[("1", "2"), ("2", "3"), ("3", "4"), ("a", "b"), ("b", "c"), ("c", "a"), ("o", "P"), ("o/drin", "o/Drin2")],
        );
        assert!(j.errors.lock().unwrap().is_empty(), "{:?}", j.errors.lock().unwrap());
        check(&base, &[("2", "1"), ("3", "2"), ("4", "3"), ("b", "a"), ("c", "b"), ("a", "c"), ("P/Drin2", "o/drin")]);
        undo(&j);
        check(&base, &orig);
        assert!(!base.join("4").exists() && !base.join("P").exists());

        // Nur die Schreibweise ändern
        let j = rename(&base, &[("a", "A")]);
        assert!(j.errors.lock().unwrap().is_empty());
        assert!(fs::read_dir(&base).unwrap().flatten().any(|e| e.file_name() == "A"));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn never_overwrites() {
        let base = setup("schutz", &["a", "b", "fremd"]);
        // „fremd“ ist nicht Teil der Auswahl; b wartet auf a und scheitert mit.
        let j = rename(&base, &[("a", "fremd"), ("b", "a")]);
        assert_eq!(j.errors.lock().unwrap().len(), 2);
        check(&base, &[("a", "a"), ("b", "b"), ("fremd", "fremd")]);
        fs::remove_dir_all(&base).unwrap();
    }
}
