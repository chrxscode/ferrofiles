use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Liegt neben der EXE eine Datei `portable.txt`, läuft FerroFiles im
/// Portable-Modus: alle Einstellungen landen im Unterordner `data` neben der EXE
/// statt in %APPDATA%.
pub fn portable_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if dir.join("portable.txt").exists() {
        Some(dir.join("data"))
    } else {
        None
    }
}

pub fn is_portable() -> bool {
    portable_data_dir().is_some()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

/// Aussehen der Oberfläche; ein Wechsel gilt ab dem nächsten Start.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Design {
    Classic,
    Glass,
}

/// Design schon vor dem Öffnen des Fensters lesen, denn Durchsichtigkeit und
/// Rahmen legt Windows beim Erstellen fest.
pub fn saved_glass(state_file: &std::path::Path) -> bool {
    std::fs::read_to_string(state_file).is_ok_and(|s| s.contains("design:Glass"))
}

/// Sprache der Oberfläche
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    System,
    German,
    English,
}

impl Language {
    pub fn apply(self) {
        match self {
            Language::System => crate::lang::from_windows(),
            l => crate::lang::set(l == Language::English),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Name,
    Size,
    Type,
    Modified,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeMode,
    pub design: Design,
    pub language: Language,
    /// Deckkraft des Glasdesigns in Prozent.
    pub glass_opacity: u8,
    pub show_hidden: bool,
    pub dual_pane: bool,
    pub pinned: Vec<PathBuf>,
    /// Anzahl paralleler Kopier-Threads für kleine Dateien.
    pub copy_threads: usize,
    /// Ab dieser Größe (MiB) wird ungepuffert und sequenziell kopiert.
    pub large_file_mib: u64,
    pub confirm_delete: bool,
    pub left_tabs: Vec<PathBuf>,
    pub right_tabs: Vec<PathBuf>,
    pub sidebar_visible: bool,
    pub preview_visible: bool,
    /// Beim Start im Hintergrund nach einer neuen Version suchen.
    pub check_updates: bool,
    /// Diese Version nicht mehr von selbst anbieten.
    pub skipped_version: String,
    /// Beim Start ohne Adminrechte fragen, ob als Administrator neu gestartet werden soll.
    pub ask_admin: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            design: Design::Classic,
            language: Language::System,
            glass_opacity: 72,
            show_hidden: false,
            dual_pane: false,
            pinned: Vec::new(),
            copy_threads: 8,
            large_file_mib: 64,
            confirm_delete: true,
            left_tabs: Vec::new(),
            right_tabs: Vec::new(),
            sidebar_visible: true,
            preview_visible: false,
            check_updates: true,
            skipped_version: String::new(),
            ask_admin: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `saved_glass` sucht im Text; ändert sich das Format, fällt es hier auf.
    #[test]
    fn design_is_found_before_start() {
        struct Mem(String);
        impl eframe::Storage for Mem {
            fn get_string(&self, _: &str) -> Option<String> {
                Some(self.0.clone())
            }
            fn set_string(&mut self, _: &str, v: String) {
                self.0 = v;
            }
            fn remove_string(&mut self, _: &str) {}
            fn flush(&mut self) {}
        }
        let f = std::env::temp_dir().join(format!("ferrofiles_design_{}", std::process::id()));
        for (design, want) in [(Design::Classic, false), (Design::Glass, true)] {
            let mut m = Mem(String::new());
            eframe::set_value(&mut m, "settings", &Settings { design, ..Default::default() });
            std::fs::write(&f, &m.0).unwrap();
            assert_eq!(saved_glass(&f), want, "{}", m.0);
        }
        std::fs::remove_file(&f).unwrap();
    }
}
