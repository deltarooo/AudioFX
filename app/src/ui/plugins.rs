//! VST3 plugins in the effects grid: a tile per plugin and one to add more.
use super::*;

#[derive(Clone, Copy)]
pub enum Tile {
    Effect(Effect),
    Plugin(u32),
    AddPlugin,
}

const TILE_HEIGHT: f32 = 80.0;
const PICKER_WIDTH: f32 = 640.0;
const PICKER_COLUMNS: usize = 3;
const CARD_HEIGHT: f32 = 52.0;
const CARD_GAP: f32 = 8.0;
// the list takes this much of the window's height, so the window fits with its title and buttons
const LIST_SHARE: f32 = 0.55;
const LIST_MIN_HEIGHT: f32 = 160.0;

impl App {
    /// Loads and drops plugins to match the live mics, plus the mic being edited so its plugin
    /// windows open. Runs whenever the settings change.
    pub(super) fn sync_plugins(&mut self) {
        let mut mics = self.settings.live_mics.clone();
        if !mics.contains(&self.settings.input) {
            mics.push(self.settings.input.clone());
        }
        let chains: Vec<(String, Vec<micfx_dsp::PluginSlot>)> = mics.into_iter().map(|mic| (mic.clone(), self.settings.mic_params(&mic).plugins.clone())).collect();
        self.plugin_host.sync(&self.shared.rack, &chains);
        self.plugins_synced = true;
    }

    /// Keeps plugin windows going and writes plugin states that changed into the settings.
    pub(super) fn plugin_tick(&mut self) {
        if !self.plugins_synced {
            self.sync_plugins();
        }
        for ((mic, id), state) in self.plugin_host.tick(&self.shared.rack) {
            if let Some(slot) = self.settings.mic_params_mut(&mic).and_then(|p| p.plugins.iter_mut().find(|s| s.id == id)) {
                slot.state = state;
            }
        }
    }

    pub(super) fn plugin_tile(&mut self, ui: &mut Ui, id: u32, width: f32) {
        let Some(index) = self.settings.params.plugins.iter().position(|s| s.id == id) else { return };
        let (rect, response) = ui.allocate_exact_size(vec2(width, TILE_HEIGHT), Sense::click());
        let switch_rect = Rect::from_min_size(rect.left_bottom() + vec2(10.0, -30.0), vec2(34.0, 20.0));
        let switch = ui.interact(switch_rect, ui.id().with(("plugin", id)), Sense::click());
        let remove_rect = Rect::from_center_size(rect.right_top() + vec2(-14.0, 14.0), Vec2::splat(18.0));
        let remove = ui.interact(remove_rect, ui.id().with(("remove plugin", id)), Sense::click());
        if switch.clicked() {
            let slot = &mut self.settings.params.plugins[index];
            slot.on = !slot.on;
        }
        let slot = self.settings.params.plugins[index].clone();
        let on = slot.on && self.settings.enabled;
        let painter = ui.painter();
        let fill = if response.hovered() { CARD_HOVER } else { CARD };
        painter.rect(rect, CornerRadius::same(RADIUS), fill, Stroke::new(1.0f32, LINE), StrokeKind::Inside);
        let clip = painter.with_clip_rect(rect.shrink(4.0).with_max_x(remove_rect.left()));
        clip.text(rect.min + vec2(10.0, 11.0), Align2::LEFT_TOP, &slot.name, FontId::proportional(13.0), if on { TEXT } else { DIM });
        clip.text(rect.min + vec2(10.0, 30.0), Align2::LEFT_TOP, "VST3", FontId::monospace(11.5), if on { MUTED } else { FAINT });
        paint_switch(painter, switch_rect, ui.ctx().animate_bool_with_time(switch.id, on, 0.12), on);
        if response.hovered() || remove.hovered() {
            cross(painter, remove_rect.center(), 4.0, if remove.hovered() { HOT } else { MUTED });
        }
        switch.on_hover_text(if on { "Turn off" } else { "Turn on" }).on_hover_cursor(egui::CursorIcon::PointingHand);
        if remove.on_hover_text("Remove").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.settings.params.plugins.remove(index);
            return;
        }
        if response.on_hover_text("Open the plugin's window").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            let key = (self.settings.input.clone(), id);
            self.plugin_host.open_editor(&self.shared.rack, &key, &slot.name);
        }
    }

    pub(super) fn add_plugin_tile(&mut self, ui: &mut Ui, width: f32) {
        let (rect, response) = ui.allocate_exact_size(vec2(width, TILE_HEIGHT), Sense::click());
        let color = if response.hovered() { TEXT } else { MUTED };
        dashed_rect(ui.painter(), rect, if response.hovered() { MUTED } else { FAINT });
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "+ Plugin", FontId::proportional(13.0), color);
        if response.on_hover_text("Add a VST3 plugin after the built-in effects").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.plugin_host.rescan();
            self.plugin_search.clear();
            self.overlay = Some(Overlay::Plugins);
        }
    }

    /// The window that lists every VST3 on the PC. True when it should close.
    pub(super) fn plugin_picker(&mut self, ctx: &egui::Context) -> bool {
        let list_height = (ctx.screen_rect().height() * LIST_SHARE).max(LIST_MIN_HEIGHT);
        let mut picked = None;
        let mut cancelled = false;
        let close = super::help::modal(ctx, "plugins", PICKER_WIDTH, |ui| {
            super::help::title(ui, "Add a plugin", "VST3 plugins on this PC. They run after the built-in effects.");
            let available = self.plugin_host.available();
            if available.is_empty() {
                ui.label(RichText::new("No VST3 plugins found. Install them into C:\\Program Files\\Common Files\\VST3, then look again.").size(13.0).color(MUTED));
            } else {
                ui.add(egui::TextEdit::singleline(&mut self.plugin_search).hint_text("Search").margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY));
                ui.add_space(12.0);
                let search = self.plugin_search.to_lowercase();
                let shown: Vec<&crate::plugins::Available> = available.iter().filter(|p| p.name.to_lowercase().contains(&search)).collect();
                egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, true]).show(ui, |ui| {
                    picked = plugin_grid(ui, &shown);
                });
                if shown.is_empty() {
                    ui.label(RichText::new("Nothing matches.").size(13.0).color(MUTED));
                }
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} found", available.len())).size(12.5).color(FAINT));
                ui.add_space(10.0);
                if link(ui, "Look again", TEXT) {
                    self.plugin_host.rescan();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    cancelled = link(ui, "Cancel", TEXT);
                });
            });
        });
        if let Some(path) = &picked {
            self.add_plugin(path);
        }
        close || cancelled || picked.is_some()
    }

    fn add_plugin(&mut self, path: &std::path::PathBuf) {
        let next = self.settings.params.plugins.iter().map(|s| s.id + 1).max().unwrap_or(1);
        let mic = self.settings.input.clone();
        if let Some(slot) = self.plugin_host.add(&self.shared.rack, &mic, path, next) {
            let name = slot.name.clone();
            self.settings.params.plugins.push(slot);
            self.plugin_host.open_editor(&self.shared.rack, &(mic, next), &name);
        }
    }
}

/// The plugins as cards, a few to a row. Gives back the one that was clicked.
fn plugin_grid(ui: &mut Ui, plugins: &[&crate::plugins::Available]) -> Option<std::path::PathBuf> {
    let width = (ui.available_width() - CARD_GAP * (PICKER_COLUMNS - 1) as f32) / PICKER_COLUMNS as f32;
    let mut picked = None;
    for row in plugins.chunks(PICKER_COLUMNS) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_GAP;
            for plugin in row {
                let (rect, response) = ui.allocate_exact_size(vec2(width, CARD_HEIGHT), Sense::click());
                let hovered = response.hovered();
                ui.painter().rect(rect, CornerRadius::same(RADIUS), if hovered { CARD_HOVER } else { BG }, Stroke::new(1.0f32, if hovered { ACCENT } else { LINE }), StrokeKind::Inside);
                let galley = ui.painter().layout(plugin.name.clone(), FontId::proportional(13.0), TEXT, width - 24.0);
                ui.painter().with_clip_rect(rect.shrink(4.0)).galley(rect.left_center() + vec2(12.0, -galley.size().y / 2.0), galley, TEXT);
                if response.on_hover_text(plugin.path.display().to_string()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    picked = Some(plugin.path.clone());
                }
            }
        });
        ui.add_space(CARD_GAP);
    }
    picked
}
