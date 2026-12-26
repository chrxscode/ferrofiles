//! Ziehen & Ablegen.
//!
//! Innerhalb des Fensters verfolgt die App das Ziehen selbst (mit Hervorhebung
//! des Ziels). Verlässt die Maus das Fenster, übernimmt das Windows-Ziehen
//! (OLE), damit andere Programme die Dateien annehmen können. Kommt die Maus
//! zurück, bricht das OLE-Ziehen ab und die App macht weiter.
//!
//! `DoDragDrop` blockiert in einer eigenen Nachrichtenschleife. Es darf deshalb
//! nicht aus dem Zeichnen heraus starten (winit ist dort nicht wiedereintritts-
//! fähig), sondern läuft über eine Nachricht an ein unsichtbares Hilfsfenster.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, LPARAM, LRESULT, POINT, S_OK, WPARAM,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, IDropSource, IDropSource_Impl,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LBUTTON, VK_RBUTTON, VK_SHIFT, VIRTUAL_KEY};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{BHID_DataObject, ILFree, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GA_ROOT, GetAncestor, GetCursorPos, GetSystemMetrics, HWND_MESSAGE, PostMessageW, RegisterClassW,
    SM_SWAPBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_LBUTTONUP, WNDCLASSW, WindowFromPoint,
};
use windows::core::{BOOL, HRESULT, HSTRING, implement, w};

const WM_START_DRAG: u32 = WM_APP + 1;

/// Was beim Ablegen von `paths` auf `dest` passiert: `Some(true)` verschieben,
/// `Some(false)` kopieren, `None` geht nicht oder wäre wirkungslos. Regeln wie
/// im Windows Explorer: gleiches Laufwerk verschiebt, sonst wird kopiert;
/// Strg erzwingt Kopieren, Umschalt Verschieben.
pub fn decide(paths: &[PathBuf], dest: &Path, ctrl: bool, shift: bool) -> Option<bool> {
    let low = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let dest_low = low(dest);
    // Nicht auf sich selbst oder in einen eigenen Unterordner.
    if paths.is_empty() || paths.iter().any(|p| dest_low.starts_with(low(p))) {
        return None;
    }
    if ctrl {
        return Some(false);
    }
    if paths.iter().all(|p| p.parent().is_some_and(|q| low(q) == dest_low)) {
        return None; // liegt schon hier
    }
    Some(shift || paths.iter().all(|p| crate::copy::same_volume(p, dest)))
}

fn down(k: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(k.0 as i32) as u16) & 0x8000 != 0 }
}

/// (Strg, Umschalt) – direkt abgefragt, da das Fenster beim Ziehen aus anderen
/// Programmen keine Tastatur-Ereignisse bekommt.
pub fn modifiers() -> (bool, bool) {
    (down(VK_CONTROL), down(VK_SHIFT))
}

/// Ist die Haupt-Maustaste gerade gedrückt?
pub fn primary_down() -> bool {
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    down(if swapped { VK_RBUTTON } else { VK_LBUTTON })
}

/// Das App-Fenster samt Hilfsfenster für das OLE-Ziehen.
#[derive(Clone, Copy)]
pub struct Window {
    hwnd: HWND,
    helper: HWND,
}

impl Window {
    /// Muss im Thread der Oberfläche aufgerufen werden.
    pub fn new(hwnd: isize) -> Option<Self> {
        let class = w!("FerroFilesDragHelper");
        unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(helper_proc), lpszClassName: class, ..Default::default() });
            let helper =
                CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).ok()?;
            Some(Window { hwnd: HWND(hwnd as *mut _), helper })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Mausposition in Pixeln relativ zum Fensterinhalt, `None` außerhalb
    /// (auch, wenn ein anderes Fenster darüber liegt).
    pub fn cursor(&self) -> Option<(f32, f32)> {
        if !cursor_over(self.hwnd) {
            return None;
        }
        let mut p = POINT::default();
        unsafe {
            GetCursorPos(&mut p).ok()?;
            ScreenToClient(self.hwnd, &mut p).as_bool().then_some((p.x as f32, p.y as f32))
        }
    }

    /// Übergibt das laufende Ziehen an Windows.
    pub fn start_ole(&self, paths: Vec<PathBuf>, ctx: eframe::egui::Context) -> OleDrag {
        let state = Arc::new(AtomicU8::new(RUNNING));
        let req = Box::into_raw(Box::new(Request { hwnd: self.hwnd, paths, state: Arc::clone(&state), ctx }));
        unsafe {
            if PostMessageW(Some(self.helper), WM_START_DRAG, WPARAM(0), LPARAM(req as isize)).is_err() {
                drop(Box::from_raw(req));
                state.store(FINISHED, Ordering::SeqCst);
            }
        }
        OleDrag(state)
    }
}

fn cursor_over(hwnd: HWND) -> bool {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p).is_ok() && GetAncestor(WindowFromPoint(p), GA_ROOT) == hwnd }
}

pub const RUNNING: u8 = 0;
/// Maus ist zurück im Fenster: die App zieht weiter.
pub const RETURNED: u8 = 1;
pub const FINISHED: u8 = 2;

pub struct OleDrag(Arc<AtomicU8>);

impl OleDrag {
    pub fn state(&self) -> u8 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Request {
    hwnd: HWND,
    paths: Vec<PathBuf>,
    state: Arc<AtomicU8>,
    ctx: eframe::egui::Context,
}

unsafe extern "system" fn helper_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_START_DRAG {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let req = unsafe { Box::from_raw(lp.0 as *mut Request) };
    let returned = Arc::new(AtomicU8::new(0));
    // Das Ergebnis (kopiert/verschoben) ist bewusst egal: Verschieben erledigt
    // das Zielprogramm selbst, FerroFiles löscht hier nie etwas.
    let _ = run_ole(&req, &returned);
    let back = returned.load(Ordering::SeqCst) == 1;
    if !back || !primary_down() {
        // Das Loslassen hat OLE verschluckt – der Oberfläche nachreichen.
        unsafe {
            let _ = PostMessageW(Some(req.hwnd), WM_LBUTTONUP, WPARAM(0), LPARAM(0));
        }
    }
    req.state.store(if back { RETURNED } else { FINISHED }, Ordering::SeqCst);
    req.ctx.request_repaint();
    LRESULT(0)
}

/// Interne Windows-Kennungen von Dateien, werden beim Verwerfen freigegeben.
pub struct Pidls(pub Vec<*const ITEMIDLIST>);
impl Drop for Pidls {
    fn drop(&mut self) {
        for p in &self.0 {
            unsafe { ILFree(Some(*p)) };
        }
    }
}

pub fn pidls(paths: &[PathBuf]) -> windows::core::Result<Pidls> {
    let mut ids = Pidls(Vec::with_capacity(paths.len()));
    for p in paths {
        let mut id: *mut ITEMIDLIST = std::ptr::null_mut();
        unsafe { SHParseDisplayName(&HSTRING::from(p.as_os_str()), None, &mut id, 0, None)? };
        ids.0.push(id);
    }
    Ok(ids)
}

/// Dasselbe Datenobjekt, das auch der Explorer beim Ziehen anbietet.
fn data_object(paths: &[PathBuf]) -> windows::core::Result<IDataObject> {
    let ids = pidls(paths)?;
    unsafe { SHCreateShellItemArrayFromIDLists(&ids.0)?.BindToHandler(None, &BHID_DataObject) }
}

fn run_ole(req: &Request, returned: &Arc<AtomicU8>) -> windows::core::Result<DROPEFFECT> {
    let data = data_object(&req.paths)?;
    let source: IDropSource = Source { hwnd: req.hwnd.0 as isize, returned: Arc::clone(returned) }.into();
    unsafe { SHDoDragDrop(Some(req.hwnd), &data, &source, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK) }
}

#[implement(IDropSource)]
struct Source {
    /// Fensterhandle als Zahl (COM-Objekte müssen `Send` sein).
    hwnd: isize,
    returned: Arc<AtomicU8>,
}

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if cursor_over(HWND(self.hwnd as *mut _)) {
            self.returned.store(1, Ordering::SeqCst);
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_rules() {
        let p = |s: &str| PathBuf::from(s);
        let d = |paths: &[&str], dest: &str, ctrl, shift| decide(&paths.iter().map(|s| p(s)).collect::<Vec<_>>(), &p(dest), ctrl, shift);
        // Gleiches Laufwerk verschiebt, anderes kopiert
        assert_eq!(d(&[r"C:\a\x.txt"], r"c:\b", false, false), Some(true));
        assert_eq!(d(&[r"C:\a\x.txt"], r"D:\b", false, false), Some(false));
        assert_eq!(d(&[r"C:\a\x.txt", r"D:\y.txt"], r"D:\b", false, false), Some(false));
        assert_eq!(d(&[r"C:\a\x.txt"], r"\\srv\daten\b", false, false), Some(false));
        assert_eq!(d(&[r"\\srv\daten\x.txt"], r"\\srv\daten\b", false, false), Some(true));
        // Tasten
        assert_eq!(d(&[r"C:\a\x.txt"], r"C:\b", true, false), Some(false));
        assert_eq!(d(&[r"C:\a\x.txt"], r"D:\b", false, true), Some(true));
        // Gleicher Ordner: nur mit Strg (Duplikat)
        assert_eq!(d(&[r"C:\a\x.txt"], r"C:\A", false, false), None);
        assert_eq!(d(&[r"C:\a\x.txt"], r"C:\a", false, true), None);
        assert_eq!(d(&[r"C:\a\x.txt"], r"C:\a", true, false), Some(false));
        // Nie auf sich selbst oder in sich hinein
        assert_eq!(d(&[r"C:\a\Ordner"], r"C:\a\ordner", true, false), None);
        assert_eq!(d(&[r"C:\a\Ordner"], r"C:\a\Ordner\tief", false, false), None);
        assert_eq!(d(&[r"C:\a\Ordner"], r"C:\a\Ordner2", false, false), Some(true));
        assert_eq!(d(&[], r"C:\a", false, false), None);
    }

    /// Das Datenobjekt für andere Programme enthält genau die Dateien.
    #[test]
    fn data_object_lists_files() {
        use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
        use windows::Win32::System::Ole::{CF_HDROP, OleInitialize, ReleaseStgMedium};
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
        let base = std::env::temp_dir().join(format!("ferrofiles_drag_{}", std::process::id()));
        std::fs::create_dir_all(base.join("Ünter ordner")).unwrap();
        let files = vec![base.join("a b.txt"), base.join("Ünter ordner")];
        std::fs::write(&files[0], "x").unwrap();
        unsafe {
            let _ = OleInitialize(None);
            let data = data_object(&files).unwrap();
            let fmt = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
            let mut medium = data.GetData(&fmt).unwrap();
            let h = HDROP(medium.u.hGlobal.0);
            let n = DragQueryFileW(h, u32::MAX, None);
            let mut got: Vec<PathBuf> = (0..n)
                .map(|i| {
                    let mut buf = [0u16; 1024];
                    let len = DragQueryFileW(h, i, Some(&mut buf)) as usize;
                    PathBuf::from(String::from_utf16_lossy(&buf[..len]))
                })
                .collect();
            ReleaseStgMedium(&mut medium);
            got.sort();
            assert_eq!(got, files);
            assert!(data_object(&[base.join("fehlt.txt")]).is_err());
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
