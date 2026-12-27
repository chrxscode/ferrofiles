//! FerroFiles als Standard-Dateimanager: Ordner, Laufwerke und Windows+E.
//!
//! Alles steht nur im Benutzerzweig der Registrierung, braucht also keine
//! Adminrechte. „Öffnen“ im Kontextmenü von Windows bleibt beim Explorer; dazu
//! kommt „In FerroFiles öffnen“, das der Doppelklick benutzt. Vorgefundene
//! Werte anderer Programme werden gesichert und beim Ausschalten zurückgeholt.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegDeleteKeyW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetKeyValueW,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::HSTRING;

const VERB: &str = "FerroFiles";
const FOLDERS: [&str; 2] = [r"Directory\shell", r"Drive\shell"];
/// Diesen Befehl führt der Explorer bei Windows+E aus. Neue Versionen von
/// Windows 11 (geprüft mit Build 26300) übergehen ihn und starten sich selbst.
const WIN_E: &str = r"CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";
const DELEGATE: &str = "DelegateExecute";

pub type Value = (REG_VALUE_TYPE, String);

/// Ort der Einträge; in den Tests ein eigener, sonst wirkungsloser Schlüssel.
struct Place {
    classes: String,
    backup: String,
}

fn place() -> Place {
    Place { classes: r"Software\Classes".into(), backup: r"Software\FerroFiles\Standard".into() }
}

/// Ist genau dieses Programm als Standard eingetragen?
pub fn is_on() -> bool {
    std::env::current_exe().is_ok_and(|e| place().owner().is_some_and(|o| same(&o, &e)))
}

pub fn set(on: bool) -> Result<(), String> {
    let r = if on {
        std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| place().enable(&exe))
    } else {
        place().disable()
    };
    notify();
    r
}

/// Beim Deinstallieren: ausschalten, außer es gilt für eine andere, noch
/// vorhandene FerroFiles.exe.
pub fn remove() -> Result<(), String> {
    let other = std::env::current_exe().is_ok_and(|e| place().owner().is_some_and(|o| !same(&o, &e) && o.exists()));
    if other { Ok(()) } else { set(false) }
}

/// Wurde die eingetragene EXE verschoben, den Pfad auf diese hier umstellen.
pub fn repair() {
    let Ok(exe) = std::env::current_exe() else { return };
    if place().owner().is_some_and(|o| !same(&o, &exe) && !o.exists()) {
        let r = place().enable(&exe);
        crate::log(&format!("Standard-Dateimanager: Pfad erneuert ({r:?})"));
        notify();
    }
}

fn notify() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

pub fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

impl Place {
    fn key(&self, sub: &str) -> String {
        format!(r"{}\{sub}", self.classes)
    }

    /// EXE, die gerade eingetragen ist.
    fn owner(&self) -> Option<PathBuf> {
        let shell = self.key(FOLDERS[0]);
        if read(&shell, "")?.1 != VERB {
            return None;
        }
        let command = read(&format!(r"{shell}\{VERB}\command"), "")?.1;
        Some(PathBuf::from(command.strip_prefix('"')?.split_once('"')?.0))
    }

    fn win_e_is_ours(&self) -> bool {
        read(&self.key(WIN_E), "").is_some_and(|v| v.1.to_lowercase().ends_with("ferrofiles.exe\" --tab"))
    }

    /// Vorgefundenen Wert merken (auch: dass es keinen gab).
    fn save(&self, name: &str, key: &str, value: &str) -> Result<(), String> {
        match read(key, value) {
            Some(v) => write(&self.backup, name, &v),
            None => {
                delete(&self.backup, name);
                Ok(())
            }
        }
    }

    fn restore(&self, name: &str, key: &str, value: &str) -> Result<(), String> {
        match read(&self.backup, name) {
            Some(v) => write(key, value, &v),
            None => {
                delete(key, value);
                Ok(())
            }
        }
    }

    fn enable(&self, exe: &Path) -> Result<(), String> {
        let r = self.write_all(exe);
        if r.is_err() {
            let _ = self.disable(); // nichts Halbes stehen lassen
        }
        r
    }

    fn write_all(&self, exe: &Path) -> Result<(), String> {
        let exe = exe.display();
        let text = |s: String| (REG_SZ, s);
        for f in FOLDERS {
            let shell = self.key(f);
            let own = format!(r"{shell}\{VERB}");
            if read(&shell, "").is_none_or(|v| v.1 != VERB) {
                self.save(f, &shell, "")?;
            }
            write(&own, "", &text(t!("In FerroFiles öffnen", "Open in FerroFiles").into()))?;
            write(&own, "Icon", &text(format!("\"{exe}\"")))?;
            write(&format!(r"{own}\command"), "", &text(format!("\"{exe}\" --tab \"%1\"")))?;
            // Zuletzt: Erst jetzt gilt der Eintrag für den Doppelklick.
            write(&shell, "", &text(VERB.into()))?;
        }
        let win_e = self.key(WIN_E);
        if !self.win_e_is_ours() {
            self.save("WinE", &win_e, "")?;
            self.save(DELEGATE, &win_e, DELEGATE)?;
        }
        write(&win_e, "", &text(format!("\"{exe}\" --tab")))?;
        // Leer: verdeckt den Eintrag von Windows, der sonst Vorrang hätte.
        write(&win_e, DELEGATE, &text(String::new()))
    }

    fn disable(&self) -> Result<(), String> {
        let mut result = Ok(());
        for f in FOLDERS {
            let shell = self.key(f);
            // Hat inzwischen ein anderes Programm übernommen, bleibt dessen Wert.
            if read(&shell, "").is_some_and(|v| v.1 == VERB) {
                result = result.and(self.restore(f, &shell, ""));
            }
            let own = HSTRING::from(format!(r"{shell}\{VERB}"));
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &own) };
            prune(&shell, &self.classes);
        }
        let win_e = self.key(WIN_E);
        if self.win_e_is_ours() {
            result = result.and(self.restore("WinE", &win_e, "")).and(self.restore(DELEGATE, &win_e, DELEGATE));
        }
        prune(&win_e, &self.classes);
        if result.is_ok() {
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.backup)) };
            prune(&self.backup, "Software");
        }
        result
    }
}

pub fn read(key: &str, name: &str) -> Option<Value> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    let (mut kind, mut size) = (REG_VALUE_TYPE::default(), 0u32);
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, &key, &name, flags, Some(&mut kind), None, Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        size = buf.len() as u32 * 2;
        if RegGetValueW(HKEY_CURRENT_USER, &key, &name, flags, Some(&mut kind), Some(buf.as_mut_ptr().cast()), Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some((kind, String::from_utf16_lossy(&buf[..len])))
    }
}

/// Legt den Schlüssel bei Bedarf an.
pub fn write(key: &str, name: &str, (kind, text): &Value) -> Result<(), String> {
    let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let r = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), kind.0, Some(data.as_ptr().cast()), data.len() as u32 * 2)
    };
    r.ok().map_err(|e| e.message())
}

fn delete(key: &str, name: &str) {
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
}

/// Löscht leere Schlüssel von `key` aufwärts, `stop` selbst bleibt.
fn prune(key: &str, stop: &str) {
    let mut key = key;
    while key.len() > stop.len() {
        let name = HSTRING::from(key);
        let mut h = HKEY::default();
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, &name, None, KEY_READ, &mut h) == ERROR_SUCCESS {
                let (mut subkeys, mut values) = (1u32, 1u32);
                let r = RegQueryInfoKeyW(h, None, None, None, Some(&mut subkeys), None, None, Some(&mut values), None, None, None, None);
                let _ = RegCloseKey(h);
                if r != ERROR_SUCCESS || subkeys + values > 0 || RegDeleteKeyW(HKEY_CURRENT_USER, &name) != ERROR_SUCCESS {
                    return;
                }
            }
        }
        let Some((up, _)) = key.rsplit_once('\\') else { return };
        key = up;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Clean(String);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.0)) };
        }
    }

    fn test_place(name: &str) -> (Place, Clean) {
        let root = format!(r"Software\FerroFilesTest_{}_{name}", std::process::id());
        (Place { classes: format!(r"{root}\Classes"), backup: format!(r"{root}\Sicherung") }, Clean(root))
    }

    fn exists(key: &str) -> bool {
        let mut h = HKEY::default();
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, KEY_READ, &mut h) == ERROR_SUCCESS && RegCloseKey(h) == ERROR_SUCCESS }
    }

    #[test]
    fn on_and_off_leaves_nothing() {
        let (p, _c) = test_place("leer");
        let exe = Path::new(r"C:\Mein Ordner\FerroFiles.exe");
        assert_eq!(p.owner(), None);
        p.enable(exe).unwrap();
        assert_eq!(p.owner().as_deref(), Some(exe));
        assert_eq!(read(&p.key(r"Drive\shell\FerroFiles\command"), "").unwrap().1, r#""C:\Mein Ordner\FerroFiles.exe" --tab "%1""#);
        assert_eq!(read(&p.key(WIN_E), DELEGATE).unwrap().1, "");
        p.disable().unwrap();
        assert_eq!(p.owner(), None);
        for k in ["Directory", "Drive", "CLSID"] {
            assert!(!exists(&p.key(k)), "{k}");
        }
        assert!(!exists(&p.backup));
    }

    #[test]
    fn other_programs_come_back() {
        use windows::Win32::System::Registry::REG_EXPAND_SZ;
        let (p, _c) = test_place("andere");
        let shell = p.key(FOLDERS[0]);
        let old = (REG_SZ, "openinfiles".to_string());
        let old_e = (REG_EXPAND_SZ, r"%LOCALAPPDATA%\files.exe".to_string());
        write(&shell, "", &old).unwrap();
        write(&format!(r"{shell}\openinfiles\command"), "", &old_e).unwrap();
        write(&p.key(WIN_E), "", &old_e).unwrap();
        p.enable(Path::new(r"C:\a\FerroFiles.exe")).unwrap();
        // Zweimal einschalten (verschobene EXE) darf die Sicherung nicht überschreiben.
        p.enable(Path::new(r"D:\b\FerroFiles.exe")).unwrap();
        assert_eq!(p.owner(), Some(PathBuf::from(r"D:\b\FerroFiles.exe")));
        p.disable().unwrap();
        assert_eq!(read(&shell, ""), Some(old));
        assert_eq!(read(&p.key(WIN_E), ""), Some(old_e.clone()));
        assert_eq!(read(&p.key(WIN_E), DELEGATE), None);
        assert_eq!(read(&format!(r"{shell}\openinfiles\command"), ""), Some(old_e));
    }

    /// Übernimmt danach ein anderes Programm, lässt Ausschalten es in Ruhe.
    #[test]
    fn later_owner_is_kept() {
        let (p, _c) = test_place("spaeter");
        p.enable(Path::new(r"C:\a\FerroFiles.exe")).unwrap();
        let other = (REG_SZ, "anderes".to_string());
        write(&p.key(FOLDERS[0]), "", &other).unwrap();
        assert_eq!(p.owner(), None);
        p.disable().unwrap();
        assert_eq!(read(&p.key(FOLDERS[0]), ""), Some(other));
        assert!(!exists(&p.key(r"Directory\shell\FerroFiles")));
        assert!(!exists(&p.key("Drive")));
    }
}
