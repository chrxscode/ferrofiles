//! `FerroFiles.exe --tab "Ordner"`: Läuft FerroFiles schon, öffnet sich der
//! Ordner dort als Tab. Übergeben wird er an ein unsichtbares Hilfsfenster.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE,
    IsIconic, MSGFLT_ALLOW, RegisterClassW, SMTO_ABORTIFHUNG, SW_RESTORE, SendMessageTimeoutW, SetForegroundWindow, ShowWindow, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_COPYDATA, WNDCLASSW,
};
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("FerroFilesTabs");
/// Kennung der Nachricht, damit fremde `WM_COPYDATA` nichts auslösen.
const TAG: usize = 0x4646_5442;

type Open = Box<dyn Fn(String) + Send + Sync>;
static TARGET: OnceLock<(isize, Open)> = OnceLock::new();

/// Der Ordner hinter `--tab`; leer heißt „Dieser PC“.
pub fn from_args(args: &[String]) -> Option<String> {
    let i = args.iter().position(|a| a == "--tab")?;
    // Aus "C:\" macht die Befehlszeile C:" – Anführungszeichen gibt es in Pfaden nicht.
    Some(args.get(i + 1).map(|a| a.trim_end_matches('"').to_string()).unwrap_or_default())
}

/// Nur dieselbe EXE gilt als dasselbe Programm.
fn title() -> Option<HSTRING> {
    Some(HSTRING::from(std::env::current_exe().ok()?.to_string_lossy().to_lowercase()))
}

/// Übergibt den Ordner an ein laufendes FerroFiles. `false`: Es läuft keines
/// oder es antwortet nicht.
pub fn send(folder: &str) -> bool {
    let Some(title) = title() else { return false };
    let mut text: Vec<u16> = folder.encode_utf16().collect();
    let data = COPYDATASTRUCT { dwData: TAG, cbData: text.len() as u32 * 2, lpData: text.as_mut_ptr().cast::<c_void>() };
    unsafe {
        let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, CLASS, &title) else { return false };
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let mut answer = 0;
        let r = SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 3000, Some(&mut answer));
        r.0 != 0 && answer == 1
    }
}

/// Nimmt ab jetzt Ordner an. Muss im Thread der Oberfläche aufgerufen werden.
pub fn listen(main: HWND, open: Open) {
    let Some(title) = title() else { return };
    if TARGET.set((main.0 as isize, open)).is_err() {
        return;
    }
    unsafe {
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: CLASS, ..Default::default() });
        if let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, &title, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) {
            // Läuft FerroFiles als Administrator, kämen Nachrichten vom Explorer
            // sonst nicht an. Mehr als „zeige diesen Ordner“ lösen sie nicht aus.
            let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_COPYDATA || lp.0 == 0 {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let data = &*(lp.0 as *const COPYDATASTRUCT);
        let Some((main, open)) = TARGET.get().filter(|_| data.dwData == TAG && data.cbData <= 65536) else { return LRESULT(0) };
        let folder = if data.lpData.is_null() || data.cbData < 2 {
            String::new()
        } else {
            let bytes = std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize);
            String::from_utf16_lossy(&bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>())
        };
        open(folder);
        let main = HWND(*main as *mut _);
        if IsIconic(main).as_bool() {
            let _ = ShowWindow(main, SW_RESTORE);
        }
        let _ = SetForegroundWindow(main);
        LRESULT(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_folder() {
        let a = |v: &[&str]| from_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["x.exe", r"C:\Daten"]), None);
        assert_eq!(a(&["x.exe", "--tab"]), Some(String::new()));
        assert_eq!(a(&["x.exe", "--tab", r"C:\Mein Ordner"]), Some(r"C:\Mein Ordner".into()));
        assert_eq!(a(&["x.exe", "--tab", "C:\""]), Some("C:".into()));
    }
}
