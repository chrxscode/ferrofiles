//! Dateivorschau am rechten Rand: Texte, PDFs (über die PDF-Darstellung von
//! Windows) und alles, wofür Windows eine Miniatur kennt (Bilder, Videos …).
//!
//! Geladen wird in Hintergrund-Threads, damit langsame Netzlaufwerke oder
//! Erweiterungen die Oberfläche nie aufhalten. Dateien, die nur in der Cloud
//! liegen, werden für die Vorschau nicht heruntergeladen.

use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, ColorImage, RichText, TextureHandle, TextureOptions};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::IRandomAccessStream;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW, HGDIOBJ};
use windows::Win32::System::Com::{COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, STREAM_SEEK_END, STREAM_SEEK_SET};
use windows::Win32::System::WinRT::{BSOS_DEFAULT, CreateRandomAccessStreamOverStream};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHCreateMemStream, SHCreateStreamOnFileEx, SIIGBF, SIIGBF_INCACHEONLY,
    SIIGBF_THUMBNAILONLY,
};
use windows::core::HSTRING;

use crate::fsutil::{self, Entry};

/// So viel vom Anfang einer Textdatei wird gezeigt.
const MAX_TEXT: usize = 64 * 1024;
const THUMB_SIZE: i32 = 1024;
const PDF_SIZE: f32 = 1600.0;
/// Beim schnellen Blättern mit den Pfeiltasten nicht jede Datei laden.
const DEBOUNCE: Duration = Duration::from_millis(80);
/// Hängende Erweiterungen dürfen nicht beliebig viele Threads sammeln.
const MAX_THREADS: usize = 4;
const MAX_COUNT: usize = 100_000;

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

enum Content {
    Image(ColorImage),
    Pdf { image: ColorImage, pages: u32 },
    Text { text: String, truncated: bool },
    Folder { dirs: usize, files: usize, more: bool },
    /// Keine Vorschau, mit Begründung
    None(String),
}

enum View {
    Image(TextureHandle),
    Pdf(TextureHandle),
    Text { text: String, truncated: bool },
    Note(String),
}

#[derive(Clone, PartialEq)]
struct Key {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    page: u32,
}

/// Was gerade markiert ist.
pub enum Item<'a> {
    Nothing,
    Many(usize, u64),
    One(&'a Entry, /* in einem ZIP */ bool),
}

#[derive(Default)]
pub struct Previewer {
    key: Option<Key>,
    since: Option<Instant>,
    slot: Option<Arc<Mutex<Option<Content>>>>,
    view: Option<View>,
    pages: u32,
    /// Letzter Mausklick lag im Vorschaubereich.
    clicked_inside: bool,
}

impl Previewer {
    /// Ist in der Vorschau Text markiert? Dann gehört Strg+C diesem Text.
    pub fn has_text_selection(&self, ctx: &egui::Context) -> bool {
        self.clicked_inside
            && matches!(self.view, Some(View::Text { .. }))
            && ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().has_selection()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn select(&mut self, key: Key) {
        if self.key.as_ref() == Some(&key) {
            return;
        }
        if self.key.as_ref().is_none_or(|k| k.path != key.path) {
            self.pages = 0;
            self.clicked_inside = false;
        }
        self.key = Some(key);
        self.since = Some(Instant::now());
        self.slot = None;
        self.view = None;
    }

    fn tick(&mut self, ctx: &egui::Context, is_dir: bool) {
        let (Some(key), Some(since)) = (&self.key, self.since) else { return };
        if self.view.is_some() {
            return;
        }
        let Some(slot) = &self.slot else {
            if since.elapsed() < DEBOUNCE || ACTIVE.load(Ordering::SeqCst) >= MAX_THREADS {
                ctx.request_repaint_after(DEBOUNCE);
                return;
            }
            let slot = Arc::new(Mutex::new(None));
            self.slot = Some(Arc::clone(&slot));
            let (path, page, ctx) = (key.path.clone(), key.page, ctx.clone());
            ACTIVE.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let c = std::panic::catch_unwind(|| load(&path, page, is_dir)).unwrap_or_else(|_| Content::None(t!("Vorschau fehlgeschlagen", "Preview failed").into()));
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
                *slot.lock().unwrap() = Some(c);
                ctx.request_repaint();
            });
            return;
        };
        let Some(content) = slot.lock().unwrap().take() else { return };
        let texture = |img: ColorImage| ctx.load_texture("preview", img, TextureOptions::LINEAR);
        self.view = Some(match content {
            Content::Image(img) => View::Image(texture(img)),
            Content::Pdf { image, pages } => {
                self.pages = pages;
                View::Pdf(texture(image))
            }
            Content::Text { text, truncated } => View::Text { text, truncated },
            Content::Folder { dirs, files, more } => {
                let plus = if more { t!("mehr als ", "more than ") } else { "" };
                View::Note(tf!("{plus}{dirs} Ordner, {files} Dateien", "{plus}{dirs} folders, {files} files"))
            }
            Content::None(why) => View::Note(why),
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, item: Item) {
        let area = ui.max_rect();
        ui.input(|i| {
            if i.pointer.any_pressed() {
                self.clicked_inside = i.pointer.interact_pos().is_some_and(|p| area.contains(p));
            }
        });
        let (e, in_zip) = match item {
            Item::Nothing => {
                self.clear();
                note(ui, t!("Datei auswählen, um eine Vorschau zu sehen", "Select a file to see a preview"));
                return;
            }
            Item::Many(n, size) => {
                self.clear();
                note(ui, &tf!("{n} Elemente ausgewählt ({})", "{n} items selected ({})", fsutil::format_size(size)));
                return;
            }
            Item::One(e, in_zip) => (e, in_zip),
        };

        ui.add(egui::Label::new(RichText::new(&e.name).strong()).truncate()).on_hover_text(&e.name);
        let mut info = vec![e.type_str.clone()];
        if !e.is_dir {
            info.push(fsutil::format_size(e.size));
        }
        info.push(e.modified_str.clone());
        info.retain(|s| !s.is_empty());
        ui.add(egui::Label::new(RichText::new(info.join(" · ")).small().weak()).wrap());

        if in_zip || e.free.is_some() {
            self.clear();
            ui.separator();
            note(ui, if in_zip { t!("Keine Vorschau in ZIP-Archiven", "No preview inside ZIP archives") } else { t!("Laufwerk", "Drive") });
            return;
        }

        let page = self.key.as_ref().filter(|k| k.path == e.path).map_or(0, |k| k.page);
        self.select(Key { path: e.path.clone(), size: e.size, modified: e.modified, page });
        self.tick(ui.ctx(), e.is_dir);

        if self.pages > 1 {
            let mut to = page;
            ui.horizontal(|ui| {
                if ui.add_enabled(page > 0, egui::Button::new("◀")).on_hover_text(t!("Vorige Seite", "Previous page")).clicked() {
                    to = page - 1;
                }
                ui.label(tf!("Seite {} von {}", "Page {} of {}", page + 1, self.pages));
                if ui.add_enabled(page + 1 < self.pages, egui::Button::new("▶")).on_hover_text(t!("Nächste Seite", "Next page")).clicked() {
                    to = page + 1;
                }
            });
            if to != page {
                self.select(Key { path: e.path.clone(), size: e.size, modified: e.modified, page: to });
                ui.ctx().request_repaint();
            }
        }
        ui.separator();

        match &self.view {
            None => {
                // Kurzes Laden nicht aufblitzen lassen.
                if self.since.is_some_and(|s| s.elapsed() > Duration::from_millis(300)) {
                    ui.vertical_centered(|ui| ui.spinner());
                } else {
                    ui.ctx().request_repaint_after(Duration::from_millis(310));
                }
            }
            Some(View::Image(t)) | Some(View::Pdf(t)) => {
                let px = t.resolution_vec2() / ui.ctx().pixels_per_point();
                let room = ui.available_size().max(egui::Vec2::splat(1.0));
                // Verkleinern ja, über die Originalgröße hinaus vergrößern nein.
                let scale = (room.x / px.x).min(room.y / px.y).min(1.0);
                ui.vertical_centered(|ui| ui.add(egui::Image::new(egui::load::SizedTexture::new(t.id(), px * scale))));
            }
            Some(View::Text { text, truncated }) => {
                egui::ScrollArea::vertical().id_salt(("preview", &e.path)).auto_shrink(false).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0)).wrap().selectable(true));
                    if *truncated {
                        ui.separator();
                        ui.label(RichText::new(tf!("Nur die ersten {} gezeigt", "Only the first {} are shown", fsutil::format_size(MAX_TEXT as u64))).small().weak());
                    }
                });
            }
            Some(View::Note(s)) => note(ui, s),
        }
    }
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.add_space(12.0);
    ui.vertical_centered(|ui| ui.add(egui::Label::new(RichText::new(text).weak()).wrap()));
}

struct Com(bool);
impl Com {
    fn new(mode: COINIT) -> Self {
        Com(unsafe { CoInitializeEx(None, mode) }.is_ok())
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn load(path: &Path, page: u32, is_dir: bool) -> Content {
    if is_dir {
        return count_folder(path);
    }
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return Content::None(tf!("Nicht lesbar: {e}", "Can’t be read: {e}")),
    };
    // OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS: Lesen würde herunterladen.
    if meta.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0 {
        return match thumbnail(path, SIIGBF_INCACHEONLY) {
            Some(img) => Content::Image(img),
            None => Content::None(t!("Datei liegt nur in der Cloud und wird für die Vorschau nicht heruntergeladen", "This file is only in the cloud and is not downloaded for the preview").into()),
        };
    }
    if meta.len() == 0 {
        return Content::None(t!("Leere Datei", "Empty file").into());
    }
    let mut head = Vec::new();
    if let Err(e) = std::fs::File::open(path).and_then(|f| f.take(MAX_TEXT as u64).read_to_end(&mut head)) {
        return Content::None(tf!("Nicht lesbar: {e}", "Can’t be read: {e}"));
    }
    if head.starts_with(b"%PDF") {
        return match pdf_page(path, page) {
            Ok((image, pages)) => Content::Pdf { image, pages },
            // Zum Beispiel mit Kennwort geschützt oder beschädigt.
            Err(e) => match thumbnail(path, SIIGBF(0)) {
                Some(img) => Content::Image(img),
                None => Content::None(tf!("PDF kann nicht angezeigt werden: {e}", "The PDF can’t be shown: {e}")),
            },
        };
    }
    let truncated = meta.len() > head.len() as u64;
    if let Some(text) = decode_text(&head, truncated) {
        return Content::Text { text, truncated };
    }
    match thumbnail(path, SIIGBF(0)) {
        Some(img) => Content::Image(img),
        None => Content::None(t!("Keine Vorschau für diesen Dateityp", "No preview for this file type").into()),
    }
}

fn count_folder(path: &Path) -> Content {
    let rd = match std::fs::read_dir(path) {
        Ok(r) => r,
        Err(e) => return Content::None(tf!("Nicht lesbar: {e}", "Can’t be read: {e}")),
    };
    let (mut dirs, mut files) = (0, 0);
    for e in rd.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            dirs += 1;
        } else {
            files += 1;
        }
        if dirs + files >= MAX_COUNT {
            return Content::Folder { dirs, files, more: true };
        }
    }
    Content::Folder { dirs, files, more: false }
}

/// Text aus dem Dateianfang, oder `None` bei Binärdaten.
fn decode_text(bytes: &[u8], truncated: bool) -> Option<String> {
    let utf16 = |b: &[u8], f: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = b.chunks_exact(2).map(|c| f([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    let text = if let Some(b) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(b, u16::from_le_bytes)
    } else if let Some(b) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(b, u16::from_be_bytes)
    } else {
        let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        // Steuerzeichen außer Tab, Zeilenumbruch, Seitenvorschub und Escape: binär.
        if b.iter().any(|c| *c < 0x20 && !matches!(c, b'\t' | b'\n' | b'\r' | 0x0C | 0x1B)) {
            return None;
        }
        match std::str::from_utf8(b) {
            Ok(s) => s.to_owned(),
            // Am Ende abgeschnittenes Zeichen
            Err(e) if truncated && e.error_len().is_none() => String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned(),
            Err(_) => b.iter().map(|c| cp1252(*c)).collect(),
        }
    };
    Some(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Ältere Windows-Texte (Codepage 1252).
fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—',
        '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&b) { HIGH[(b - 0x80) as usize] } else { b as char }
}

/// Dieselbe Miniatur, die auch der Explorer zeigt.
fn thumbnail(path: &Path, extra: SIIGBF) -> Option<ColorImage> {
    // Viele Erweiterungen erwarten einen Thread im Apartment-Modus.
    let _com = Com::new(COINIT_APARTMENTTHREADED);
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let hbm = item.GetImage(SIZE { cx: THUMB_SIZE, cy: THUMB_SIZE }, SIIGBF(SIIGBF_THUMBNAILONLY.0 | extra.0)).ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(HGDIOBJ(hbm.0), std::mem::size_of::<BITMAP>() as i32, Some((&mut bm as *mut BITMAP).cast()));
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        let px = if w > 0 && h > 0 { crate::icons::bitmap_bits(hbm, w, h) } else { None };
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let mut px = px?;
        let opaque = px.chunks_exact(4).all(|c| c[3] == 0);
        for c in px.chunks_exact_mut(4) {
            c.swap(0, 2); // BGRA -> RGBA
            if opaque {
                c[3] = 255;
            }
        }
        // Je nach Dateityp ist die Deckkraft schon eingerechnet oder nicht.
        let size = [w as usize, h as usize];
        if px.chunks_exact(4).any(|c| c[..3].iter().any(|v| *v > c[3])) {
            Some(ColorImage::from_rgba_unmultiplied(size, &px))
        } else {
            Some(ColorImage::from_rgba_premultiplied(size, &px))
        }
    }
}

/// Eine PDF-Seite als Bild und die Seitenzahl.
fn pdf_page(path: &Path, page: u32) -> windows::core::Result<(ColorImage, u32)> {
    // Windows liest den Datenstrom aus eigenen Threads. Im Apartment-Modus
    // müsste es dafür in diesen Thread zurück, der aber wartet: Stillstand.
    let _com = Com::new(COINIT_MULTITHREADED);
    unsafe {
        // STGM_READ | STGM_SHARE_DENY_NONE: andere Programme nicht aussperren.
        let file = SHCreateStreamOnFileEx(&HSTRING::from(path.as_os_str()), 0x40, 0, false, None)?;
        let input: IRandomAccessStream = CreateRandomAccessStreamOverStream(&file, BSOS_DEFAULT)?;
        let doc = PdfDocument::LoadFromStreamAsync(&input)?.join()?;
        let pages = doc.PageCount()?;
        let p = doc.GetPage(page.min(pages.saturating_sub(1)))?;
        let size = p.Size()?;
        let scale = PDF_SIZE / size.Width.max(size.Height).max(1.0);
        let opts = PdfPageRenderOptions::new()?;
        opts.SetDestinationWidth((size.Width * scale).max(1.0) as u32)?;
        opts.SetDestinationHeight((size.Height * scale).max(1.0) as u32)?;

        let mem = SHCreateMemStream(None).ok_or_else(windows::core::Error::from_thread)?;
        let out: IRandomAccessStream = CreateRandomAccessStreamOverStream(&mem, BSOS_DEFAULT)?;
        p.RenderWithOptionsToStreamAsync(&out, &opts)?.join()?;
        let mut len = 0u64;
        mem.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
        mem.Seek(0, STREAM_SEEK_SET, None)?;
        let mut png = vec![0u8; len as usize];
        let mut read = 0u32;
        mem.Read(png.as_mut_ptr().cast(), png.len() as u32, Some(&mut read)).ok()?;
        png.truncate(read as usize);
        let img = eframe::icon_data::from_png_bytes(&png)
            .map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?;
        Ok((ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba), pages))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_encodings() {
        assert_eq!(decode_text("Grüße\r\nZeile".as_bytes(), false).unwrap(), "Grüße\nZeile");
        assert_eq!(decode_text(b"Gr\xFC\xDFe \x80", false).unwrap(), "Grüße €");
        assert_eq!(decode_text(b"\xEF\xBB\xBFabc", false).unwrap(), "abc");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'a', 0, 0xFC, 0], false).unwrap(), "aü");
        assert_eq!(decode_text(&[0xFE, 0xFF, 0, b'a'], false).unwrap(), "a");
        // Mitten im Zeichen abgeschnitten: kein Ausweichen auf Codepage 1252
        assert_eq!(decode_text(&"aü".as_bytes()[..2], true).unwrap(), "a");
        assert!(decode_text(b"MZ\x90\x00\x03", false).is_none());
    }

    /// Kleinstes PDF mit zwei Seiten (100 x 200 Punkte).
    fn pdf() -> Vec<u8> {
        let objs = [
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>",
        ];
        let mut s = String::from("%PDF-1.4\n");
        let mut pos = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            pos.push(s.len());
            s += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let xref = s.len();
        s += "xref\n0 5\n0000000000 65535 f \n";
        for p in pos {
            s += &format!("{p:010} 00000 n \n");
        }
        s += &format!("trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n");
        s.into_bytes()
    }

    #[test]
    fn loads_each_kind() {
        let base = std::env::temp_dir().join(format!("ferrofiles_preview_{}", std::process::id()));
        std::fs::create_dir_all(base.join("Unterordner")).unwrap();
        let file = |name: &str, data: &[u8]| {
            let p = base.join(name);
            std::fs::write(&p, data).unwrap();
            p
        };
        let txt = file("a.txt", &vec![b'x'; MAX_TEXT + 10]);
        assert!(matches!(load(&txt, 0, false), Content::Text { truncated: true, text } if text.len() == MAX_TEXT));

        let png = file("bild.png", include_bytes!("../assets/ferrofiles.png"));
        let Content::Image(img) = load(&png, 0, false) else { panic!("kein Bild") };
        assert!(img.resolution()[0] == img.resolution()[1] && img.resolution()[0] > 16);
        // Farbe nie heller als die Deckkraft, sonst bekommt der Rand helle Zacken.
        assert!(img.pixels().iter().all(|p| p.r().max(p.g()).max(p.b()) <= p.a()));
        assert!(img.pixels().iter().any(|p| p.a() < 255) && img.pixels().iter().any(|p| p.a() == 255));

        let doc = file("doc.pdf", &pdf());
        match load(&doc, 0, false) {
            Content::Pdf { image, pages } => assert_eq!((image.resolution(), pages), ([800, 1600], 2)),
            Content::None(e) => panic!("{e}"),
            _ => panic!("kein PDF"),
        }
        assert!(matches!(load(&doc, 1, false), Content::Pdf { image, .. } if image.resolution() == [1600, 800]));

        assert!(matches!(load(&file("leer.txt", b""), 0, false), Content::None(_)));
        assert!(matches!(load(&file("x.bin", &[0, 1, 2, 3]), 0, false), Content::None(_)));
        assert!(matches!(load(&file("kaputt.pdf", b"%PDF-1.4 kaputt"), 0, false), Content::None(_)));
        assert!(matches!(load(&base.join("fehlt"), 0, false), Content::None(_)));
        assert!(matches!(load(&base, 0, true), Content::Folder { dirs: 1, files: 6, more: false }));
        // Nichts bleibt gesperrt: alles muss sich sofort löschen lassen.
        std::fs::remove_dir_all(&base).unwrap();
    }
}
