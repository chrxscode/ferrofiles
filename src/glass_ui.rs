//! Anordnung der Oberfläche im Design „Glas“ (Bausteine: `glass.rs`).

use super::*;
use crate::glass::{self, Icon};
use egui::{Margin, Panel, ResizeDirection, ViewportCommand, pos2, vec2};

impl ExplorerApp {
    pub(super) fn glass_background(&mut self, ui: &egui::Ui) {
        // Beim Start und nach jeder Größenänderung einige Bilder lang.
        let size = ui.ctx().content_rect().size();
        if self.glass_clear.0 != size {
            self.glass_clear = (size, 5);
        }
        if let Some(w) = self.window.filter(|_| self.glass_clear.1 > 0) {
            self.glass_clear.1 -= 1;
            crate::glass::clear_backing(w.hwnd());
            ui.ctx().request_repaint();
        }
        // Ohne Unschärfe von Windows wäre Durchsichtiges kaum lesbar.
        let opacity = if self.blur { self.settings.glass_opacity.clamp(20, 100) as f32 / 100.0 } else { 1.0 };
        let rect = ui.ctx().content_rect();
        glass::background(&ui.ctx().layer_painter(egui::LayerId::background()), rect, opacity);
    }

    /// Titelleiste mit Tabs; ersetzt die von Windows.
    pub(super) fn glass_titlebar(&mut self, ui: &mut egui::Ui) {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let mut actions = Vec::new();
        let mut zones = Vec::new();
        Panel::top("glass_title").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 10, right: 6, top: 6, bottom: 2 })).show(ui, |ui| {
            // Zuerst anlegen: Alles Weitere liegt darüber, der Rest verschiebt das Fenster.
            let bar = egui::Rect::from_min_size(ui.max_rect().min - vec2(10.0, 6.0), vec2(ui.max_rect().width() + 16.0, 40.0));
            let drag = ui.interact(bar, egui::Id::unique("glass_drag"), Sense::click_and_drag());
            if drag.double_clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            } else if drag.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
            ui.spacing_mut().interact_size.y = 32.0;
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(logo.id(), vec2(22.0, 22.0))));
                }
                if glass::icon_button(ui, Icon::PanelLeft, t!("Seitenleiste", "Sidebar"), true, false).clicked() {
                    self.settings.sidebar_visible = !self.settings.sidebar_visible;
                }
                if self.settings.dual_pane || self.usage[0].is_some() {
                    ui.label("FerroFiles");
                } else {
                    let w = (ui.available_width() - 230.0).max(60.0);
                    self.glass_tabs(ui, 0, w, &mut actions, &mut zones);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if glass::icon_button(ui, Icon::Close, t!("Schließen", "Close"), true, false).clicked() {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                    let (icon, name) = if maximized { (Icon::Restore, t!("Verkleinern", "Restore")) } else { (Icon::Square, t!("Maximieren", "Maximize")) };
                    if glass::icon_button(ui, icon, name, true, false).clicked() {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                    if glass::icon_button(ui, Icon::Minus, t!("Minimieren", "Minimize"), true, false).clicked() {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    if let crate::update::State::Available(r) | crate::update::State::Downloading(r) = self.updater.state() {
                        if ui.button(RichText::new(format!("Update {}", r.version)).color(theme::ACCENT)).clicked() {
                            self.dialog = Some(Dialog::Update);
                        }
                    }
                    if crate::elevate::is_admin() {
                        ui.label(RichText::new("Admin").small().color(theme::YELLOW)).on_hover_text(t!("FerroFiles läuft mit Administratorrechten", "FerroFiles is running as administrator"));
                    }
                });
            });
        });
        self.drop_zones.extend(zones);
        for a in actions {
            self.do_action(0, a);
        }
    }

    pub(super) fn glass_tabs(&mut self, ui: &mut egui::Ui, pane: usize, width: f32, actions: &mut Vec<Action>, zones: &mut Vec<(egui::Rect, PathBuf)>) {
        let mut close: Option<usize> = None;
        let mut activate: Option<usize> = None;
        egui::ScrollArea::horizontal().id_salt(("glass_tabs", pane)).max_width(width).show(ui, |ui| {
            ui.horizontal(|ui| {
                let n = self.panes[pane].tabs.len();
                for (i, t) in self.panes[pane].tabs.iter().enumerate() {
                    let title = t.loc.title();
                    let title = if title.chars().count() > 24 { format!("{}…", title.chars().take(23).collect::<String>()) } else { title };
                    let icon = match &t.loc {
                        Location::Zip { .. } => Icon::Archive,
                        Location::Drives => Icon::Home,
                        Location::Dir(p) if p.parent().is_none() => Icon::Drive,
                        Location::Dir(_) => Icon::Folder,
                    };
                    let r = glass::item(ui, icon, &title, i == self.panes[pane].active, None, if n > 1 { 26.0 } else { 0.0 });
                    if let Some(d) = drop_dir(&t.loc) {
                        zones.push((r.rect.intersect(ui.clip_rect()), d));
                    }
                    if n > 1 {
                        let c = egui::Rect::from_center_size(pos2(r.rect.right() - 16.0, r.rect.center().y), egui::Vec2::splat(20.0));
                        let x = ui.interact(c, egui::Id::unique(("glass_tab_close", t.id)), Sense::click());
                        if x.hovered() {
                            ui.painter().rect_filled(c, 6.0, glass::white(28));
                        }
                        if x.hovered() || r.contains_pointer() || i == self.panes[pane].active {
                            glass::paint_icon(ui.painter(), c.shrink(3.5), Icon::Close, glass::white(200));
                        }
                        if x.on_hover_text(t!("Tab schließen (Strg+W)", "Close tab (Ctrl+W)")).clicked() || r.middle_clicked() {
                            close = Some(i);
                        }
                    }
                    if r.clicked() {
                        activate = Some(i);
                    }
                    r.on_hover_text(t.loc.display());
                }
            });
        });
        if glass::icon_button(ui, Icon::Plus, t!("Neuer Tab (Strg+T)", "New tab (Ctrl+T)"), true, false).clicked() {
            actions.push(Action::OpenNewTab(self.panes[pane].tab().loc.clone()));
        }
        if let Some(i) = activate {
            self.panes[pane].active = i;
            self.active = pane;
        }
        if let Some(i) = close {
            let p = &mut self.panes[pane];
            p.tabs.remove(i);
            // Links vom aktiven Tab geschlossen: derselbe Tab bleibt aktiv.
            if i < p.active {
                p.active -= 1;
            }
            p.active = p.active.min(p.tabs.len() - 1);
        }
    }

    /// Navigationszeile über die ganze Breite (nur einspaltig).
    pub(super) fn glass_nav_panel(&mut self, ui: &mut egui::Ui) {
        if self.settings.dual_pane || self.usage[0].is_some() {
            return;
        }
        let mut actions = Vec::new();
        let mut zones = Vec::new();
        Panel::top("glass_nav").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin::symmetric(10, 4))).show(ui, |ui| {
            self.glass_nav(ui, 0, &mut actions, &mut zones);
        });
        self.drop_zones.extend(zones);
        for a in actions {
            self.do_action(0, a);
        }
    }

    pub(super) fn glass_nav(&mut self, ui: &mut egui::Ui, pane: usize, actions: &mut Vec<Action>, zones: &mut Vec<(egui::Rect, PathBuf)>) {
        ui.spacing_mut().interact_size.y = 32.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let tab = self.panes[pane].tab();
            for (icon, name, on, a) in [
                (Icon::Left, t!("Zurück (Alt+Pfeil links)", "Back (Alt+Left arrow)"), !tab.back.is_empty(), Action::Back),
                (Icon::Right, t!("Vor (Alt+Pfeil rechts)", "Forward (Alt+Right arrow)"), !tab.fwd.is_empty(), Action::Forward),
                (Icon::Up, t!("Übergeordneter Ordner (Alt+Pfeil hoch)", "Up one folder (Alt+Up arrow)"), tab.loc.parent().is_some(), Action::Up),
                (Icon::Refresh, t!("Aktualisieren (Strg+R)", "Refresh (Ctrl+R)"), true, Action::Refresh),
            ] {
                if glass::icon_button(ui, icon, name, on, false).clicked() {
                    actions.push(a);
                }
            }
            let instant = tab.instant.is_some();
            // Die Sofortsuche hat ihr eigenes großes Feld über der Liste.
            let filter_w = if instant { 0.0 } else { 210.0f32.min(ui.available_width() * 0.32).max(0.0) };
            let addr_w = (ui.available_width() - filter_w - 12.0).max(10.0);
            self.address_bar(ui, pane, addr_w, actions, zones);
            if !instant {
                self.filter_field(ui, pane, filter_w, actions);
            }
        });
    }

    /// Großes Suchfeld über der Dateiliste, solange die Sofortsuche läuft.
    pub(super) fn glass_search(&mut self, ui: &mut egui::Ui, pane: usize, actions: &mut Vec<Action>) {
        egui::Frame::new().fill(Color32::from_black_alpha(90)).corner_radius(12).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(26.0), Sense::hover());
                glass::paint_icon(ui.painter(), r.shrink(2.0), Icon::Bolt, theme::ACCENT);
                let w = (ui.available_width() - 44.0).max(40.0);
                self.filter_field(ui, pane, w, actions);
                if glass::icon_button(ui, Icon::Close, t!("Sofortsuche beenden (Esc)", "Close instant search (Esc)"), true, false).clicked() {
                    actions.push(Action::ClearSearch);
                }
            });
        });
    }

    pub(super) fn glass_toolbar(&mut self, ui: &mut egui::Ui) {
        let pane = self.active;
        let mut actions = Vec::new();
        Panel::top("glass_tools").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin::symmetric(8, 2))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let tab = self.panes[pane].tab();
                let files = self.usage[pane].is_none();
                let folder = files && tab.loc.fs_dir().is_some();
                let any = files && !tab.selected_entries().is_empty() && !matches!(tab.loc, Location::Drives);
                let paste = folder && self.clip.is_some();
                // Wird es eng, verliert zuerst „Neuer Ordner“ seinen Text, dann die Sofortsuche.
                let width = ui.available_width();
                let tip = t!("Neuer Ordner (F7)", "New folder (F7)");
                let new = if width < 580.0 {
                    glass::icon_button(ui, Icon::PlusCircle, tip, folder, false)
                } else {
                    ui.add_enabled_ui(folder, |ui| glass::item(ui, Icon::PlusCircle, t!("Neuer Ordner", "New folder"), false, None, 0.0)).inner.on_hover_text(tip)
                };
                if new.clicked() {
                    actions.push(Action::NewFolder);
                }
                // Mit Namen und weg vom Filterfeld, sonst hält man sie für dessen Lupe.
                let instant = tab.instant.is_some();
                let tip = t!("Sofortsuche: findet Dateien auf dem ganzen Laufwerk schon beim Tippen (Strg+Umschalt+F)", "Instant search: finds files on the whole drive as you type (Ctrl+Shift+F)");
                let search = if width < 490.0 {
                    glass::icon_button(ui, Icon::Bolt, tip, files, instant)
                } else {
                    ui.add_enabled_ui(files, |ui| glass::item(ui, Icon::Bolt, t!("Sofortsuche", "Instant search"), instant, None, 0.0)).inner.on_hover_text(tip)
                };
                if search.clicked() {
                    actions.push(Action::ToggleInstant);
                }
                ui.add_space(8.0);
                for (icon, name, on, a) in [
                    (Icon::Cut, t!("Ausschneiden (Strg+X)", "Cut (Ctrl+X)"), any && folder, Action::Cut),
                    (Icon::Copy, t!("Kopieren (Strg+C)", "Copy (Ctrl+C)"), any, Action::Copy),
                    (Icon::Paste, t!("Einfügen (Strg+V)", "Paste (Ctrl+V)"), paste, Action::Paste),
                    (Icon::Rename, t!("Umbenennen (F2)", "Rename (F2)"), any && folder, Action::StartRename),
                    (Icon::Trash, t!("Löschen (Entf)", "Delete (Del)"), any && folder, Action::Delete(false)),
                ] {
                    if glass::icon_button(ui, icon, name, on, false).clicked() {
                        actions.push(a);
                    }
                }
                let more = glass::icon_button(ui, Icon::Dots, t!("Mehr", "More"), true, false);
                egui::Popup::menu(&more).show(|ui| self.glass_menu(ui));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if glass::icon_button(ui, Icon::PanelRight, t!("Vorschau (Alt+P)", "Preview (Alt+P)"), true, self.settings.preview_visible).clicked() {
                        self.settings.preview_visible = !self.settings.preview_visible;
                    }
                    if glass::icon_button(ui, Icon::Columns, t!("Zweispaltig", "Dual pane"), true, self.settings.dual_pane).clicked() {
                        self.toggle_dual();
                    }
                });
            });
        });
        for a in actions {
            self.do_action(pane, a);
        }
    }

    fn glass_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_width(220.0);
        let entry = |ui: &mut egui::Ui, icon: Icon, text: &str, on: bool| -> bool {
            let hit = glass::item(ui, icon, text, on, Some(220.0), 0.0).clicked();
            if hit {
                ui.close();
            }
            hit
        };
        if let Some(u) = self.undo_label() {
            if entry(ui, Icon::Undo, &u, false) {
                self.undo();
            }
        }
        if entry(ui, Icon::Compare, t!("Spalten vergleichen", "Compare panes"), self.compare_on) {
            self.toggle_compare();
        }
        if entry(ui, Icon::Chart, t!("Speicher analysieren", "Analyze storage"), self.usage[self.active].is_some()) {
            self.toggle_usage();
        }
        if entry(ui, Icon::Eye, t!("Versteckte anzeigen", "Show hidden files"), self.settings.show_hidden) {
            self.toggle_hidden();
        }
        if entry(ui, Icon::Gear, t!("Einstellungen", "Settings"), self.show_settings) {
            self.show_settings = !self.show_settings;
        }
        if entry(ui, Icon::Info, t!("Über FerroFiles", "About FerroFiles"), false) {
            self.dialog = Some(Dialog::About);
        }
    }

    /// Fenster an den Rändern in der Größe ändern; ohne Windows-Rahmen unsere Aufgabe.
    pub(super) fn glass_resize(&self, ctx: &egui::Context) {
        let (pos, pressed, max) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_pressed(), i.viewport().maximized.unwrap_or(false)));
        let Some(p) = pos.filter(|_| !max) else { return };
        let r = ctx.content_rect();
        const E: f32 = 5.0;
        if r.shrink(E).contains(p) {
            return;
        }
        // Am Rand zählen die letzten Pixel vor der Ecke schon zur Ecke.
        const C: f32 = 16.0;
        let (w, e, n, s) = (p.x < r.left() + C, p.x > r.right() - C, p.y < r.top() + C, p.y > r.bottom() - C);
        use egui::CursorIcon as Cur;
        let (dir, cursor) = match (w, e, n, s) {
            (true, _, true, _) => (ResizeDirection::NorthWest, Cur::ResizeNwSe),
            (_, true, _, true) => (ResizeDirection::SouthEast, Cur::ResizeNwSe),
            (_, true, true, _) => (ResizeDirection::NorthEast, Cur::ResizeNeSw),
            (true, _, _, true) => (ResizeDirection::SouthWest, Cur::ResizeNeSw),
            (true, ..) => (ResizeDirection::West, Cur::ResizeHorizontal),
            (_, true, ..) => (ResizeDirection::East, Cur::ResizeHorizontal),
            (_, _, true, _) => (ResizeDirection::North, Cur::ResizeVertical),
            (_, _, _, true) => (ResizeDirection::South, Cur::ResizeVertical),
            _ => return,
        };
        ctx.set_cursor_icon(cursor);
        if pressed {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}
