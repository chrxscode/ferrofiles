//! Das klassische Windows-Kontextmenü (`IContextMenu`) mit allen Einträgen
//! installierter Programme: 7-Zip, „Senden an“, Virenscanner usw.
//!
//! Wie beim Ziehen ([`crate::dragdrop`]) blockiert das Menü in einer eigenen
//! Nachrichtenschleife und läuft daher über ein unsichtbares Hilfsfenster. Das
//! bekommt auch die Nachrichten, mit denen Erweiterungen Untermenüs füllen.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    BHID_SFObject, BHID_SFUIObject, CMF_EXTENDEDVERBS, CMF_ITEMMENU, CMF_NORMAL, CMIC_MASK_CONTROL_DOWN, CMIC_MASK_PTINVOKE,
    CMIC_MASK_SHIFT_DOWN, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, IShellFolder,
    IShellItem, SHCreateItemFromIDList, SHCreateShellItemArrayFromIDLists,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos, HMENU, PostMessageW, RegisterClassW, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{HSTRING, Interface, PCSTR, PCWSTR, PSTR, w};

use crate::dragdrop::{modifiers, pidls};

const WM_OPEN_MENU: u32 = WM_APP + 1;
/// `CMIC_MASK_UNICODE`: die Textfelder mit W gelten.
const MASK_UNICODE: u32 = 0x4000;
const ID_FIRST: u32 = 1;
const ID_LAST: u32 = 0x7FFF;

thread_local! {
    /// Gerade offenes Menü, für die Nachrichten seiner Untermenüs.
    static CURRENT: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug)]
pub enum Target {
    /// Markierte Elemente
    Items(Vec<PathBuf>),
    /// Freie Fläche eines Ordners
    Background(PathBuf),
}

#[derive(Debug)]
pub enum Outcome {
    /// Menü ohne Auswahl geschlossen
    Dismissed,
    /// Windows hat den Befehl ausgeführt
    Done,
    /// Diesen Befehl übernimmt FerroFiles selbst
    Verb(String),
    Failed(String),
}

type Slot = Arc<Mutex<Option<Outcome>>>;

/// Ergebnis eines geöffneten Menüs, sobald es geschlossen ist.
pub struct Pending(Slot);

impl Pending {
    pub fn take(&self) -> Option<Outcome> {
        self.0.lock().unwrap().take()
    }
}

#[derive(Clone, Copy)]
pub struct ShellMenu {
    hwnd: HWND,
    helper: HWND,
}

struct Request {
    hwnd: HWND,
    target: Target,
    /// Befehle, die FerroFiles selbst ausführt (z. B. wegen Rückgängig).
    own: Vec<&'static str>,
    slot: Slot,
    ctx: eframe::egui::Context,
}

impl ShellMenu {
    /// Muss im Thread der Oberfläche aufgerufen werden.
    pub fn new(hwnd: HWND) -> Option<Self> {
        let class = w!("FerroFilesMenuHelper");
        unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(helper_proc), lpszClassName: class, ..Default::default() });
            // Kein reines Nachrichtenfenster: Menüs brauchen ein echtes (unsichtbares).
            let helper = CreateWindowExW(WS_EX_TOOLWINDOW, class, w!(""), WS_POPUP, 0, 0, 0, 0, Some(hwnd), None, None, None).ok()?;
            Some(ShellMenu { hwnd, helper })
        }
    }

    /// Öffnet das Menü an der Mausposition.
    pub fn open(&self, target: Target, own: Vec<&'static str>, ctx: eframe::egui::Context) -> Pending {
        let slot = Slot::default();
        let req = Box::into_raw(Box::new(Request { hwnd: self.hwnd, target, own, slot: Arc::clone(&slot), ctx }));
        unsafe {
            if let Err(e) = PostMessageW(Some(self.helper), WM_OPEN_MENU, WPARAM(0), LPARAM(req as isize)) {
                drop(Box::from_raw(req));
                *slot.lock().unwrap() = Some(Outcome::Failed(e.message()));
            }
        }
        Pending(slot)
    }
}

unsafe extern "system" fn helper_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_OPEN_MENU => {
            let req = unsafe { Box::from_raw(lp.0 as *mut Request) };
            let out = run(&req, hwnd).unwrap_or_else(|e| Outcome::Failed(e.message()));
            *req.slot.lock().unwrap() = Some(out);
            req.ctx.request_repaint();
            LRESULT(0)
        }
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
            // Klon statt Leihe: Die Erweiterung kann hierher zurückrufen.
            let menu = CURRENT.with(|c| c.borrow().clone());
            unsafe {
                if let Some(m) = menu {
                    if let Ok(m3) = m.cast::<IContextMenu3>() {
                        let mut res = LRESULT(0);
                        if m3.HandleMenuMsg2(msg, wp, lp, Some(&mut res)).is_ok() {
                            return res;
                        }
                    } else if let Ok(m2) = m.cast::<IContextMenu2>() {
                        if m2.HandleMenuMsg(msg, wp, lp).is_ok() {
                            return LRESULT(if msg == WM_INITMENUPOPUP { 0 } else { 1 });
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

fn context_menu(target: &Target, hwnd: HWND) -> windows::core::Result<IContextMenu> {
    unsafe {
        match target {
            Target::Items(paths) => SHCreateShellItemArrayFromIDLists(&pidls(paths)?.0)?.BindToHandler(None, &BHID_SFUIObject),
            Target::Background(dir) => {
                let ids = pidls(std::slice::from_ref(dir))?;
                let item: IShellItem = SHCreateItemFromIDList(ids.0[0])?;
                let folder: IShellFolder = item.BindToHandler(None, &BHID_SFObject)?;
                folder.CreateViewObject(hwnd)
            }
        }
    }
}

/// Füllt ein Menü mit den Einträgen von Windows und den Erweiterungen.
fn fill(menu: &IContextMenu, target: &Target, extended: bool) -> windows::core::Result<Menu> {
    let mut flags = CMF_NORMAL;
    if matches!(target, Target::Items(_)) {
        flags |= CMF_ITEMMENU;
    }
    if extended {
        flags |= CMF_EXTENDEDVERBS;
    }
    unsafe {
        let h = Menu(CreatePopupMenu()?);
        menu.QueryContextMenu(h.0, 0, ID_FIRST, ID_LAST, flags).ok()?;
        Ok(h)
    }
}

/// Sprachunabhängiger Name eines Befehls, z. B. `delete`.
fn verb_of(menu: &IContextMenu, id: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    unsafe { menu.GetCommandString((id - ID_FIRST) as usize, GCS_VERBW, None, PSTR(buf.as_mut_ptr().cast()), 255).ok()? };
    let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
    (len > 0).then(|| String::from_utf16_lossy(&buf[..len]).to_lowercase())
}

fn run(req: &Request, helper: HWND) -> windows::core::Result<Outcome> {
    let menu = context_menu(&req.target, req.hwnd)?;
    let (_, shift) = modifiers();
    let h = fill(&menu, &req.target, shift)?;
    let mut pos = POINT::default();
    let id = unsafe {
        GetCursorPos(&mut pos)?;
        CURRENT.with(|c| *c.borrow_mut() = Some(menu.clone()));
        let id = TrackPopupMenuEx(h.0, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pos.x, pos.y, helper, None);
        CURRENT.with(|c| *c.borrow_mut() = None);
        id.0 as u32
    };
    if id < ID_FIRST {
        return Ok(Outcome::Dismissed);
    }
    if let Some(v) = verb_of(&menu, id).filter(|v| req.own.contains(&v.as_str())) {
        return Ok(Outcome::Verb(v));
    }
    let dir = match &req.target {
        Target::Items(p) => p[0].parent().unwrap_or(&p[0]),
        Target::Background(d) => d,
    };
    match invoke(&menu, id, dir, req.hwnd, pos) {
        // Vom Benutzer abgebrochen (z. B. UAC-Abfrage): kein Fehler.
        Err(e) if e.code().0 as u32 & 0xFFFF == 1223 => Ok(Outcome::Done),
        r => r.map(|()| Outcome::Done),
    }
}

fn invoke(menu: &IContextMenu, id: u32, dir: &Path, hwnd: HWND, pos: POINT) -> windows::core::Result<()> {
    let (ctrl, shift) = modifiers();
    let mut mask = MASK_UNICODE | CMIC_MASK_PTINVOKE;
    if ctrl {
        mask |= CMIC_MASK_CONTROL_DOWN;
    }
    if shift {
        mask |= CMIC_MASK_SHIFT_DOWN;
    }
    let dir = HSTRING::from(dir.as_os_str());
    let verb = (id - ID_FIRST) as usize;
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: mask,
        hwnd,
        lpVerb: PCSTR(verb as *const u8),
        lpVerbW: PCWSTR(verb as *const u16),
        lpDirectoryW: PCWSTR(dir.as_ptr()),
        nShow: 1,
        ptInvoke: pos,
        ..Default::default()
    };
    unsafe { menu.InvokeCommand((&info as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::OleInitialize;
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuItemID};

    fn verbs(target: &Target) -> Vec<(String, u32)> {
        let menu = context_menu(target, HWND::default()).unwrap();
        let h = fill(&menu, target, false).unwrap();
        (0..unsafe { GetMenuItemCount(Some(h.0)) })
            .map(|i| unsafe { GetMenuItemID(h.0, i) })
            .filter(|id| (ID_FIRST..=ID_LAST).contains(id))
            .filter_map(|id| verb_of(&menu, id).map(|v| (v, id)))
            .collect()
    }

    #[test]
    fn windows_menu_has_known_verbs() {
        let _ = unsafe { OleInitialize(None) };
        let base = std::env::temp_dir().join(format!("ferrofiles_menu_{}", std::process::id()));
        std::fs::create_dir_all(base.join("Ordner")).unwrap();
        let files = vec![base.join("a.txt"), base.join("Ordner")];
        std::fs::write(&files[0], "x").unwrap();
        let has = |t: Target, wanted: &[&str]| {
            let v = verbs(&t);
            for w in wanted {
                assert!(v.iter().any(|(x, _)| x == w), "{w} fehlt in {t:?}: {v:?}");
            }
        };
        // Diese Namen fängt FerroFiles ab; ändert Windows sie, fällt es hier auf.
        has(Target::Items(files.clone()), &["cut", "copy", "delete", "properties"]);
        has(Target::Items(vec![files[1].clone()]), &["open", "delete"]);
        // „Einfügen“ bietet Windows nur an, solange Dateien in der Zwischenablage liegen (CF_HDROP = 15).
        if unsafe { windows::Win32::System::DataExchange::IsClipboardFormatAvailable(15) }.is_ok() {
            has(Target::Items(vec![files[1].clone()]), &["paste"]);
        }
        // „Einfügen“ liefert Windows auf der freien Fläche nicht mit.
        has(Target::Background(base.clone()), &["properties"]);
        assert!(context_menu(&Target::Items(vec![base.join("fehlt.txt")]), HWND::default()).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
