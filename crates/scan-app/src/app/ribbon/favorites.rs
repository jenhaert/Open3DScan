use super::*;
use crate::preferences::{config_path, save_atomic};
use egui::containers::menu::{MenuConfig, SubMenuButton};
use std::io;

pub(super) struct Pins {
    pub list: Vec<Tool>,
    path: Option<PathBuf>,
    read_error: Option<io::Error>,
}
impl Default for Pins {
    fn default() -> Self {
        Self::load(
            (!cfg!(test))
                .then(config_path)
                .flatten()
                .map(|p| p.with_file_name("favorites.conf")),
        )
    }
}
impl Pins {
    fn load(path: Option<PathBuf>) -> Self {
        let (list, read_error) = match path.as_deref().map(Self::read) {
            Some(Ok(list)) => (list, None),
            Some(Err(e)) if e.kind() != io::ErrorKind::NotFound => (DEFAULT.to_vec(), Some(e)),
            _ => (DEFAULT.to_vec(), None),
        };
        Self {
            list,
            path,
            read_error,
        }
    }
    fn read(path: &std::path::Path) -> io::Result<Vec<Tool>> {
        let mut list = Vec::new();
        for key in std::fs::read_to_string(path)?.lines() {
            let &t = ALL
                .iter()
                .find(|t| t.key() == key)
                .ok_or(io::ErrorKind::InvalidData)?;
            if list.contains(&t) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            list.push(t);
        }
        Ok(list)
    }
    fn toggle(&mut self, t: Tool) {
        if self.list.contains(&t) {
            self.list.retain(|&x| x != t)
        } else {
            self.list.push(t)
        }
    }
    fn save(&self) -> io::Result<()> {
        if let Some(err) = &self.read_error {
            return Err(io::Error::new(err.kind(), err.to_string()));
        }
        let data = self
            .list
            .iter()
            .map(|t| t.key())
            .collect::<Vec<_>>()
            .join("\n");
        if cfg!(test) && self.path.is_none() {
            return Ok(());
        }
        save_atomic(
            self.path.as_ref().ok_or(std::io::ErrorKind::NotFound)?,
            data.as_bytes(),
        )
    }
}
impl RaptorStudioApp {
    fn persist(&mut self, ui: &Ui) {
        if let Err(e) = self.ribbon.pins.save() {
            self.toasts.push(Toast {
                level: LogLevel::Warn,
                message: format!(
                    "{}: {e}",
                    self.settings
                        .tr("Favoriten nicht gespeichert", "Favorites not saved")
                ),
                created: Instant::now(),
            });
        }
        ui.ctx().request_repaint();
    }
    fn reset_button(&mut self, ui: &mut Ui) {
        if ui
            .button(
                self.settings
                    .tr("Auf Standard zurücksetzen", "Reset to defaults"),
            )
            .clicked()
        {
            self.ribbon.pins.list = DEFAULT.to_vec();
            self.persist(ui);
        }
    }
    pub(super) fn menu(
        &mut self,
        resp: &Response,
        items: &[Tool],
        s: &AppStateSnapshot,
        action: &mut Option<Tool>,
    ) {
        let global = items == ALL;
        if resp.clicked() {
            self.ribbon.query.clear();
        }
        Popup::menu(resp)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(286.);
                if global {
                    let search = ui.add(
                        egui::TextEdit::singleline(&mut self.ribbon.query)
                            .desired_width(280.)
                            .hint_text(
                                self.settings
                                    .tr("Alle Werkzeuge durchsuchen", "Search all tools"),
                            ),
                    );
                    if resp.clicked() {
                        search.request_focus();
                    }
                    ui.separator();
                }
                let query = if global {
                    self.ribbon.query.trim().to_lowercase()
                } else {
                    String::new()
                };
                ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() - 230.).clamp(120., 480.))
                    .show(ui, |ui| {
                        let mut any = false;
                        for &t in items {
                            let item = t.item();
                            if ![item.label.0, item.label.1]
                                .iter()
                                .any(|name| name.to_lowercase().contains(&query))
                            {
                                continue;
                            }
                            any = true;
                            ui.push_id(
                                (
                                    t,
                                    s.project_epoch,
                                    s.active_node,
                                    s.timelines
                                        .iter()
                                        .find(|v| Some(v.node) == s.active_node)
                                        .map(|v| v.cursor),
                                ),
                                |ui| self.catalog_row(ui, t, s, action),
                            );
                        }
                        if !any {
                            ui.label(self.settings.tr("Keine Treffer", "No results"));
                        }
                    });
            });
    }
    fn catalog_row(
        &mut self,
        ui: &mut Ui,
        t: Tool,
        s: &AppStateSnapshot,
        action: &mut Option<Tool>,
    ) {
        let item = t.item();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            let pinned = self.ribbon.pins.list.contains(&t);
            let reason = self.missing(t, s);
            let label = self.text(item.label);
            let main = ui.add_enabled(
                reason.is_none(),
                Button::new(label).min_size(vec2(216., 24.)),
            );
            if main.clicked() {
                *action = Some(t);
                ui.close();
            }
            main.on_hover_text(self.text(item.tip))
                .on_disabled_hover_text(reason.unwrap_or_default());
            let (mark, _) = ui.allocate_exact_size(vec2(14., 22.), Sense::hover());
            if pinned {
                ui.painter().text(
                    mark.center(),
                    Align2::CENTER_CENTER,
                    "★",
                    FontId::proportional(14.),
                    ACCENT_CYAN,
                );
            }
            SubMenuButton::new("⋯")
                .config(MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside))
                .ui(ui, |ui| {
                    ui.set_min_width(212.);
                    ui.strong(label);
                    let toggle = if pinned {
                        self.settings
                            .tr("Aus Favoriten entfernen", "Remove from favorites")
                    } else {
                        self.settings
                            .tr("Zu Favoriten hinzufügen", "Add to favorites")
                    };
                    if ui.button(toggle).clicked() {
                        self.ribbon.pins.toggle(t);
                        self.persist(ui);
                    }
                    ui.separator();
                    if ui
                        .button(self.settings.tr("Favoriten bearbeiten", "Edit favorites"))
                        .clicked()
                    {
                        self.ribbon.editing = true;
                        Popup::close_all(ui.ctx());
                    }
                    self.reset_button(ui);
                });
        });
    }

    pub(super) fn edit_favorites(&mut self, ctx: &egui::Context) {
        let mut open = self.ribbon.editing;
        if !open {
            return;
        }
        egui::Window::new(self.settings.tr("Favoriten bearbeiten", "Edit favorites"))
            .open(&mut open)
            .default_pos(ctx.content_rect().center() - vec2(165., 160.))
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                self.reset_button(ui);
                ui.separator();
                ScrollArea::vertical().max_height(430.).show(ui, |ui| {
                    let list = self.ribbon.pins.list.clone();
                    for (i, &t) in list
                        .iter()
                        .chain(ALL.iter().filter(|t| !list.contains(t)))
                        .enumerate()
                    {
                        ui.push_id(t, |ui| {
                            ui.horizontal(|ui| {
                                let mut pinned = i < list.len();
                                if ui
                                    .allocate_ui(vec2(225., 24.), |ui| {
                                        ui.checkbox(&mut pinned, self.text(t.item().label))
                                    })
                                    .inner
                                    .changed()
                                {
                                    self.ribbon.pins.toggle(t);
                                    self.persist(ui);
                                }
                                if i < list.len() {
                                    for (symbol, to) in [("↑", i.saturating_sub(1)), ("↓", i + 1)]
                                    {
                                        if ui
                                            .add_enabled(
                                                i != to && to < list.len(),
                                                Button::new(symbol),
                                            )
                                            .clicked()
                                        {
                                            self.ribbon.pins.list.swap(i, to);
                                            self.persist(ui);
                                        }
                                    }
                                }
                            })
                        });
                    }
                });
            });
        self.ribbon.editing = open;
    }
}

#[test]
fn pins_do_not_replace_invalid_files() {
    let path = std::env::temp_dir().join(format!("invalid-pins-{}", std::process::id()));
    for data in [b"\xff".as_slice(), b"unknown-tool"] {
        std::fs::write(&path, data).unwrap();
        let mut pins = Pins::load(Some(path.clone()));
        pins.toggle(Tool::Grid);
        let result = pins.save();
        let saved = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(result.is_err());
        assert_eq!(saved, data);
    }
}

#[test]
fn pins_are_ordered_per_user_and_empty_is_not_reset() {
    let path = std::env::temp_dir().join(format!("ribbon-test-{}", std::process::id()));
    let load = || Pins::load(Some(path.clone()));
    let mut p = load();
    assert_eq!(p.list, DEFAULT);
    p.toggle(Tool::Grid);
    p.toggle(Tool::Grid);
    p.save().unwrap();
    assert_eq!(load().list, [Tool::Fit, Tool::Undo, Tool::Grid]);
    p.list.clear();
    p.save().unwrap();
    assert!(load().list.is_empty());
    assert!(ALL.contains(&Tool::Grid));
    std::fs::remove_file(path).unwrap();
}
