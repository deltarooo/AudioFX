//! VST3 plugins in the effects grid: a tile per plugin and one to add more.
use super::*;

#[derive(Clone, Copy)]
pub enum Tile {
    Effect(Effect),
    Plugin(u32),
    AddPlugin,
}

const TILE_HEIGHT: f32 = 80.0;
const PICKER_WIDTH: f32 = 300.0;
const PICKER_HEIGHT: f32 = 320.0;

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
        let response = response.on_hover_text("Add a VST3 plugin after the built-in effects").on_hover_cursor(egui::CursorIcon::PointingHand);
        let id = ui.make_persistent_id("add_plugin");
        if response.clicked() {
            self.plugin_host.rescan();
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        let mut picked = None;
        egui::popup_below_widget(ui, id, &response, PopupCloseBehavior::CloseOnClickOutside, |ui| {
            ui.set_min_width(PICKER_WIDTH);
            let available = self.plugin_host.available();
            if available.is_empty() {
                ui.label(RichText::new("No VST3 plugins found. Install them into C:\\Program Files\\Common Files\\VST3.").size(12.5).color(MUTED));
                return;
            }
            egui::ScrollArea::vertical().max_height(PICKER_HEIGHT).show(ui, |ui| {
                for plugin in available {
                    if ui.selectable_label(false, &plugin.name).clicked() {
                        picked = Some(plugin.path);
                        ui.memory_mut(|m| m.close_popup());
                    }
                }
            });
        });
        if let Some(path) = picked {
            let next = self.settings.params.plugins.iter().map(|s| s.id + 1).max().unwrap_or(1);
            let mic = self.settings.input.clone();
            if let Some(slot) = self.plugin_host.add(&self.shared.rack, &mic, &path, next) {
                let name = slot.name.clone();
                self.settings.params.plugins.push(slot);
                self.plugin_host.open_editor(&self.shared.rack, &(mic, next), &name);
            }
        }
    }
}
