//! Design „Glas“: dunkles, durchscheinendes Fenster mit eigener Titelleiste und
//! schwebenden Symbolen. Hier liegen Fenstereffekt, Hintergrund und Bausteine;
//! die Anordnung steht in `glass_ui.rs`.

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{self, Color32, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};

use crate::theme::ACCENT;

/// Steht beim Start fest: Durchsichtige Fenster lassen sich nicht nachträglich umschalten.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::Relaxed);
}

/// Lässt Windows den Hintergrund unscharf durchscheinen (Windows 11 ab 22H2).
/// `false`: nicht verfügbar, dann muss das Fenster deckend gezeichnet werden.
pub fn enable_blur(hwnd: HWND) -> bool {
    let set = |attr: DWMWINDOWATTRIBUTE, v: i32| unsafe { DwmSetWindowAttribute(hwnd, attr, std::ptr::from_ref(&v).cast(), 4).is_ok() };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    set(DWMWA_WINDOW_CORNER_PREFERENCE, 2); // rund
    set(DWMWA_SYSTEMBACKDROP_TYPE, 3) // Acryl
}

/// Unter dem Grafikinhalt liegt noch die alte Zeichenfläche von Windows, anfangs
/// hell gefüllt. Schwarz ohne Deckkraft lässt das Glas durch.
pub fn clear_backing(hwnd: HWND) {
    use windows::Win32::Graphics::Gdi::{BLACKNESS, GetDC, PatBlt, ReleaseDC};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut r = Default::default();
    unsafe {
        if GetClientRect(hwnd, &mut r).is_ok() {
            let dc = GetDC(Some(hwnd));
            let _ = PatBlt(dc, 0, 0, r.right, r.bottom, BLACKNESS);
            ReleaseDC(Some(hwnd), dc);
        }
    }
}

pub fn white(alpha: u8) -> Color32 {
    Color32::from_white_alpha(alpha)
}

/// Dunkle Glasfläche mit zwei weichen Spiegelungen.
pub fn background(p: &Painter, rect: Rect, opacity: f32) {
    p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(9, 9, 11, (opacity * 255.0) as u8));
    let at = |x: f32, y: f32| pos2(rect.left() + rect.width() * x, rect.top() + rect.height() * y);
    sheen(p, [at(-0.1, 0.95), at(0.35, 0.75), at(0.3, 0.1), at(1.05, -0.1)], rect.width() * 0.16, 15);
    sheen(p, [at(0.45, 1.1), at(0.55, 0.6), at(0.85, 0.75), at(1.1, 0.25)], rect.width() * 0.12, 11);
}

/// Band entlang einer Bézier-Kurve: feine Lichtkante, dahinter auslaufender Schimmer.
fn sheen(p: &Painter, c: [Pos2; 4], width: f32, alpha: u8) {
    const N: usize = 48;
    let point = |t: f32| {
        let u = 1.0 - t;
        (c[0].to_vec2() * (u * u * u) + c[1].to_vec2() * (3.0 * u * u * t) + c[2].to_vec2() * (3.0 * u * t * t) + c[3].to_vec2() * (t * t * t)).to_pos2()
    };
    let mut mesh = Mesh::default();
    for i in 0..=N {
        let t = i as f32 / N as f32;
        let dir = (point((t + 0.01).min(1.0)) - point((t - 0.01).max(0.0))).normalized();
        let a = point(t);
        // In der Mitte am hellsten, an den Enden ausgeblendet
        let fade = (t * std::f32::consts::PI).sin();
        for (off, k) in [(-1.2, 0.0), (0.0, 2.4), (1.2, 1.0), (width, 0.0)] {
            mesh.colored_vertex(a + dir.rot90() * off, white((alpha as f32 * fade * k) as u8));
        }
        if i > 0 {
            let b = (i as u32) * 4;
            for k in 0..3 {
                mesh.add_triangle(b - 4 + k, b - 3 + k, b + k);
                mesh.add_triangle(b - 3 + k, b + k, b + 1 + k);
            }
        }
    }
    p.add(Shape::mesh(mesh));
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Folder,
    Home,
    Drive,
    Archive,
    Gear,
    Info,
    Plus,
    PlusCircle,
    Minus,
    Square,
    Restore,
    Close,
    Left,
    Right,
    Up,
    Refresh,
    Search,
    Bolt,
    Cut,
    Copy,
    Paste,
    Rename,
    Trash,
    Dots,
    Columns,
    PanelLeft,
    PanelRight,
    Undo,
    Compare,
    Chart,
    Eye,
}

/// Zeichnet ein Liniensymbol (Raster 24 × 24) in `rect`.
pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width() / 24.0;
    let stroke = Stroke::new((1.7 * s).max(1.1), color);
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * s;
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|(x, y)| at(*x, *y)).collect(), stroke));
    };
    let circle = |x: f32, y: f32, r: f32| {
        p.circle_stroke(at(x, y), r * s, stroke);
    };
    let dot = |x: f32, y: f32| {
        p.circle_filled(at(x, y), 1.5 * s, color);
    };
    let frame = |a: f32, b: f32, c: f32, d: f32, r: f32| {
        p.rect_stroke(Rect::from_min_max(at(a, b), at(c, d)), r * s, stroke, StrokeKind::Middle);
    };
    match icon {
        Icon::Folder => line(&[(12.0, 8.0), (20.0, 8.0), (21.0, 9.0), (21.0, 18.0), (20.0, 19.0), (4.0, 19.0), (3.0, 18.0), (3.0, 6.0), (4.0, 5.0), (9.5, 5.0), (12.0, 8.0)]),
        Icon::Home => {
            line(&[(3.0, 12.0), (12.0, 4.0), (21.0, 12.0)]);
            line(&[(5.5, 10.0), (5.5, 20.0), (18.5, 20.0), (18.5, 10.0)]);
            line(&[(10.0, 20.0), (10.0, 14.0), (14.0, 14.0), (14.0, 20.0)]);
        }
        Icon::Drive => {
            frame(3.0, 7.0, 21.0, 17.0, 2.5);
            line(&[(6.5, 12.0), (12.0, 12.0)]);
            dot(17.0, 12.0);
        }
        Icon::Archive => {
            frame(4.0, 9.0, 20.0, 20.0, 1.5);
            frame(3.0, 4.0, 21.0, 9.0, 1.5);
            line(&[(10.0, 13.0), (14.0, 13.0)]);
        }
        Icon::Gear => {
            circle(12.0, 12.0, 2.8);
            circle(12.0, 12.0, 6.6);
            for i in 0..8 {
                let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                line(&[(12.0 + cos * 6.6, 12.0 + sin * 6.6), (12.0 + cos * 9.3, 12.0 + sin * 9.3)]);
            }
        }
        Icon::Info => {
            circle(12.0, 12.0, 8.8);
            line(&[(12.0, 11.0), (12.0, 16.5)]);
            dot(12.0, 7.8);
        }
        Icon::Plus => {
            line(&[(12.0, 5.0), (12.0, 19.0)]);
            line(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::PlusCircle => {
            circle(12.0, 12.0, 8.8);
            line(&[(12.0, 8.0), (12.0, 16.0)]);
            line(&[(8.0, 12.0), (16.0, 12.0)]);
        }
        Icon::Minus => line(&[(6.0, 12.0), (18.0, 12.0)]),
        Icon::Square => frame(6.0, 6.0, 18.0, 18.0, 1.5),
        Icon::Restore => {
            frame(5.0, 8.0, 16.0, 19.0, 1.5);
            line(&[(8.0, 5.0), (19.0, 5.0), (19.0, 16.0)]);
        }
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::Left => {
            line(&[(20.0, 12.0), (4.0, 12.0)]);
            line(&[(10.0, 6.0), (4.0, 12.0), (10.0, 18.0)]);
        }
        Icon::Right => {
            line(&[(4.0, 12.0), (20.0, 12.0)]);
            line(&[(14.0, 6.0), (20.0, 12.0), (14.0, 18.0)]);
        }
        Icon::Up => {
            line(&[(12.0, 20.0), (12.0, 4.0)]);
            line(&[(6.0, 10.0), (12.0, 4.0), (18.0, 10.0)]);
        }
        Icon::Refresh => {
            let arc: Vec<(f32, f32)> = (0..=24)
                .map(|i| {
                    let (sin, cos) = (-0.6 + i as f32 / 24.0 * 5.3f32).sin_cos();
                    (12.0 + cos * 8.0, 12.0 + sin * 8.0)
                })
                .collect();
            line(&arc);
            line(&[(19.5, 3.5), (18.6, 7.5), (14.5, 7.0)]);
        }
        Icon::Search => {
            circle(10.5, 10.5, 6.5);
            line(&[(15.3, 15.3), (20.5, 20.5)]);
        }
        Icon::Bolt => line(&[(13.0, 2.5), (4.5, 13.5), (11.5, 13.5), (10.5, 21.5), (19.5, 10.0), (12.5, 10.0), (13.0, 2.5)]),
        Icon::Cut => {
            circle(6.5, 17.5, 2.8);
            circle(17.5, 17.5, 2.8);
            line(&[(8.2, 15.2), (16.5, 4.0)]);
            line(&[(15.8, 15.2), (7.5, 4.0)]);
        }
        Icon::Copy => {
            frame(8.0, 8.0, 20.0, 20.0, 2.0);
            line(&[(16.0, 8.0), (16.0, 5.0), (15.0, 4.0), (5.0, 4.0), (4.0, 5.0), (4.0, 15.0), (5.0, 16.0), (8.0, 16.0)]);
        }
        Icon::Paste => {
            line(&[(9.0, 5.0), (6.0, 5.0), (5.0, 6.0), (5.0, 20.0), (6.0, 21.0), (18.0, 21.0), (19.0, 20.0), (19.0, 6.0), (18.0, 5.0), (15.0, 5.0)]);
            frame(9.0, 3.0, 15.0, 7.0, 1.0);
        }
        Icon::Rename => {
            line(&[(12.0, 5.0), (12.0, 19.0)]);
            line(&[(9.5, 4.0), (12.0, 5.0), (14.5, 4.0)]);
            line(&[(9.5, 20.0), (12.0, 19.0), (14.5, 20.0)]);
            line(&[(8.5, 8.0), (3.0, 8.0), (3.0, 16.0), (8.5, 16.0)]);
            line(&[(15.5, 8.0), (21.0, 8.0), (21.0, 16.0), (15.5, 16.0)]);
        }
        Icon::Trash => {
            line(&[(4.0, 7.0), (20.0, 7.0)]);
            line(&[(9.0, 7.0), (9.0, 4.0), (15.0, 4.0), (15.0, 7.0)]);
            line(&[(5.7, 7.0), (6.6, 20.0), (17.4, 20.0), (18.3, 7.0)]);
            line(&[(10.0, 11.0), (10.0, 16.5)]);
            line(&[(14.0, 11.0), (14.0, 16.5)]);
        }
        Icon::Dots => [5.5, 12.0, 18.5].into_iter().for_each(|x| dot(x, 12.0)),
        Icon::Columns | Icon::PanelLeft | Icon::PanelRight => {
            frame(4.0, 4.5, 20.0, 19.5, 2.0);
            let x = if icon == Icon::Columns { 12.0 } else if icon == Icon::PanelLeft { 9.0 } else { 15.0 };
            line(&[(x, 4.5), (x, 19.5)]);
        }
        Icon::Undo => {
            line(&[(9.0, 5.0), (4.0, 10.0), (9.0, 15.0)]);
            line(&[(4.0, 10.0), (15.0, 10.0), (18.5, 11.5), (20.0, 15.0), (18.5, 18.5), (15.0, 20.0), (11.0, 20.0)]);
        }
        Icon::Compare => {
            line(&[(12.0, 4.0), (12.0, 20.0)]);
            line(&[(8.0, 20.0), (16.0, 20.0)]);
            line(&[(5.0, 7.0), (19.0, 7.0)]);
            line(&[(5.0, 7.0), (2.0, 14.0), (8.0, 14.0), (5.0, 7.0)]);
            line(&[(19.0, 7.0), (16.0, 14.0), (22.0, 14.0), (19.0, 7.0)]);
        }
        Icon::Chart => {
            circle(12.0, 12.0, 8.8);
            line(&[(12.0, 3.2), (12.0, 12.0), (20.8, 12.0)]);
        }
        Icon::Eye => {
            line(&[(2.0, 12.0), (6.0, 7.5), (12.0, 5.5), (18.0, 7.5), (22.0, 12.0), (18.0, 16.5), (12.0, 18.5), (6.0, 16.5), (2.0, 12.0)]);
            circle(12.0, 12.0, 2.8);
        }
    }
}

/// In Ruhe unsichtbar, beim Darüberfahren und Klicken leicht hervorgehoben.
fn highlight(ui: &Ui, r: &Response) {
    let (fill, line) = if r.is_pointer_button_down_on() {
        (30, 62)
    } else if r.hovered() || r.has_focus() {
        (16, 30)
    } else {
        return;
    };
    ui.painter().rect(r.rect, 8.0, white(fill), Stroke::new(1.0, white(line)), StrokeKind::Inside);
}

fn describe(r: &Response, enabled: bool, selected: bool, text: &str) {
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, text));
}

/// Schwebendes Symbol; der Name erscheint als Hinweis. `on` = eingeschaltet (orange).
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str, enabled: bool, on: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(32.0), if enabled { Sense::click() } else { Sense::hover() });
    if enabled {
        highlight(ui, &r);
    }
    let color = match (enabled, on) {
        (false, _) => white(70),
        (_, true) => ACCENT,
        _ if icon == Icon::Bolt => ACCENT,
        _ if r.hovered() => Color32::WHITE,
        _ => white(200),
    };
    paint_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(18.0)), icon, color);
    describe(&r, enabled, on, name);
    r.on_hover_text(name)
}

/// Schwebender Eintrag mit Symbol und Text für Seitenleiste, Tabs und Menüs.
/// `right`: Platz, der rechts frei bleiben soll.
pub fn item(ui: &mut Ui, icon: Icon, text: &str, selected: bool, width: Option<f32>, right: f32) -> Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = if selected { Color32::WHITE } else { white(215) };
    let want = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), color).size().x;
    let w = width.unwrap_or(want + 42.0 + right).max(40.0);
    let (rect, r) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    highlight(ui, &r);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width((w - 42.0 - right).max(8.0) + 1.0);
    let galley = ui.painter().layout_job(job);
    let c = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(18.0));
    // Der Blitz der Sofortsuche ist immer orange, damit er auffällt.
    paint_icon(ui.painter(), c, icon, if selected || icon == Icon::Bolt { ACCENT } else { white(165) });
    ui.painter().galley(pos2(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0), galley, color);
    describe(&r, true, selected, text);
    r
}
