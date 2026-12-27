//! Zusammenspiel mit dem Installer (`installer.iss`).

use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

/// Schlüssel, den Inno Setup für „Installierte Apps“ anlegt.
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6B0E2C1F-6C0E-4B7C-9E0B-8E3B7B1F4A52}_is1";

/// Nur für die installierte EXE, nicht für portable Kopien.
pub fn on_startup() {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    let Some((_, place)) = crate::standard::read(KEY, "InstallLocation") else { return };
    if !crate::standard::same(std::path::Path::new(place.trim_end_matches('\\')), dir) {
        return;
    }
    // Daran erkennt die Deinstallation, dass FerroFiles noch läuft. Windows
    // räumt das Objekt beim Beenden weg.
    let _ = unsafe { CreateMutexW(None, false, w!("FerroFilesInstalled")) };
    // Nach einem eingebauten Update zeigte Windows sonst die alte Version an.
    if let Some((kind, v)) = crate::standard::read(KEY, "DisplayVersion") {
        let own = env!("CARGO_PKG_VERSION");
        if v != own {
            let _ = crate::standard::write(KEY, "DisplayVersion", &(kind, own.into()));
        }
    }
}
