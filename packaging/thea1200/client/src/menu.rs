//! TV-friendly Pause Menu and server-driven Creative Block Picker for keyboard, mouse, or gamepad.

use crate::gles::entities::item_accent_color;
use crate::gles::ui::Ui2dRenderer;
use crate::hud::HudAssets;
use crate::input::MenuEvent;

/// One item offered in the paginated Creative Block Picker (populated from server `CreativeContent`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaletteEntry {
    pub label: String,
    pub item_id: String,
    pub metadata: u32,
    pub creative_network_id: Option<u32>,
    pub count: u16,
}

const PALETTE_COLS: usize = 6;
const PALETTE_ROWS: usize = 6;
const PAGE_SIZE: usize = PALETTE_COLS * PALETTE_ROWS;

/// Active modal overlay state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ActiveMenu {
    #[default]
    None,
    Pause,
    Palette,
}

/// Action returned to the live session loop when a menu item is triggered.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MenuCommand {
    Resume,
    OpenPalette,
    ToggleGameMode,
    CycleTimeOfDay,
    PickItem {
        item_id: String,
        creative_network_id: Option<u32>,
        count: u16,
    },
    Quit,
}

const TIME_PRESETS: &[(&str, &str)] = &[
    ("DAY", "/time day"),
    ("NOON", "/time noon"),
    ("SUNSET", "/time sunset"),
    ("NIGHT", "/time night"),
    ("CYCLE", "/time cycle"),
];

/// Owns Pause Menu and paginated Block Picker focus, hover and command dispatch.
#[derive(Default)]
pub struct MenuState {
    pub active: ActiveMenu,
    pause_index: usize,
    palette_index: usize,
    palette_page: usize,
    time_preset_index: usize,
}

impl MenuState {
    pub fn is_open(&self) -> bool {
        self.active != ActiveMenu::None
    }

    pub fn toggle_pause(&mut self) {
        self.active = match self.active {
            ActiveMenu::None => {
                self.pause_index = 0;
                ActiveMenu::Pause
            }
            ActiveMenu::Pause | ActiveMenu::Palette => ActiveMenu::None,
        };
    }

    pub fn toggle_palette(&mut self) {
        self.active = match self.active {
            ActiveMenu::Palette => ActiveMenu::None,
            ActiveMenu::None | ActiveMenu::Pause => ActiveMenu::Palette,
        };
    }

    /// Returns the chat command string for the current time preset and advances to the next one.
    pub fn next_time_command(&mut self) -> &'static str {
        let (_, cmd) = TIME_PRESETS[self.time_preset_index];
        self.time_preset_index = (self.time_preset_index + 1) % TIME_PRESETS.len();
        cmd
    }

    /// Processes keyboard/gamepad/mouse menu events and returns any triggered command.
    pub fn update(
        &mut self,
        events: &[MenuEvent],
        viewport: [i32; 2],
        local_world: bool,
        palette: &[PaletteEntry],
    ) -> Option<MenuCommand> {
        match self.active {
            ActiveMenu::None => None,
            ActiveMenu::Pause => {
                self.update_pause(events, viewport, local_world, !palette.is_empty())
            }
            ActiveMenu::Palette => self.update_palette(events, viewport, palette),
        }
    }

    fn pause_item_count(local_world: bool, has_palette: bool) -> usize {
        if local_world {
            5
        } else if has_palette {
            3
        } else {
            2
        }
    }

    fn pause_button_rect(viewport: [i32; 2], index: usize, count: usize) -> [f32; 4] {
        let w = viewport[0].max(1) as f32;
        let h = viewport[1].max(1) as f32;
        let bw = 380.0;
        let bh = 46.0;
        let gap = 12.0;
        let total_h = count as f32 * bh + (count.saturating_sub(1)) as f32 * gap;
        let x = (w - bw) * 0.5;
        let y0 = (h - total_h) * 0.5 + 24.0;
        [x, y0 + index as f32 * (bh + gap), bw, bh]
    }

    fn update_pause(
        &mut self,
        events: &[MenuEvent],
        viewport: [i32; 2],
        local_world: bool,
        has_palette: bool,
    ) -> Option<MenuCommand> {
        let count = Self::pause_item_count(local_world, has_palette);
        self.pause_index = self.pause_index.min(count - 1);
        for &ev in events {
            match ev {
                MenuEvent::Up => {
                    self.pause_index = (self.pause_index + count - 1) % count;
                }
                MenuEvent::Down => {
                    self.pause_index = (self.pause_index + 1) % count;
                }
                MenuEvent::Back => {
                    self.active = ActiveMenu::None;
                    return Some(MenuCommand::Resume);
                }
                MenuEvent::Confirm => {
                    return self.trigger_pause_index(self.pause_index, local_world, has_palette);
                }
                MenuEvent::Click([mx, my]) => {
                    for idx in 0..count {
                        let r = Self::pause_button_rect(viewport, idx, count);
                        if point_in_rect(mx, my, r) {
                            self.pause_index = idx;
                            return self.trigger_pause_index(idx, local_world, has_palette);
                        }
                    }
                }
                MenuEvent::Left | MenuEvent::Right => {}
            }
        }
        None
    }

    fn trigger_pause_index(
        &mut self,
        index: usize,
        local_world: bool,
        has_palette: bool,
    ) -> Option<MenuCommand> {
        if local_world {
            match index {
                0 => {
                    self.active = ActiveMenu::None;
                    Some(MenuCommand::Resume)
                }
                1 => {
                    self.active = ActiveMenu::Palette;
                    Some(MenuCommand::OpenPalette)
                }
                2 => Some(MenuCommand::ToggleGameMode),
                3 => Some(MenuCommand::CycleTimeOfDay),
                4 => Some(MenuCommand::Quit),
                _ => None,
            }
        } else if has_palette {
            match index {
                0 => {
                    self.active = ActiveMenu::None;
                    Some(MenuCommand::Resume)
                }
                1 => {
                    self.active = ActiveMenu::Palette;
                    Some(MenuCommand::OpenPalette)
                }
                2 => Some(MenuCommand::Quit),
                _ => None,
            }
        } else {
            match index {
                0 => {
                    self.active = ActiveMenu::None;
                    Some(MenuCommand::Resume)
                }
                1 => Some(MenuCommand::Quit),
                _ => None,
            }
        }
    }

    fn palette_panel(viewport: [i32; 2]) -> [f32; 4] {
        let w = viewport[0].max(1) as f32;
        let h = viewport[1].max(1) as f32;
        [w * 0.5 - 248.0, h * 0.5 - 278.0, 496.0, 560.0]
    }

    fn palette_page_buttons(viewport: [i32; 2]) -> ([f32; 4], [f32; 4]) {
        let panel = Self::palette_panel(viewport);
        let y = panel[1] + 42.0;
        let prev = [panel[0] + 24.0, y, 108.0, 28.0];
        let next = [panel[0] + panel[2] - 132.0, y, 108.0, 28.0];
        (prev, next)
    }

    fn palette_cell_rect(viewport: [i32; 2], local_index: usize) -> [f32; 4] {
        let panel = Self::palette_panel(viewport);
        let cell = 64.0;
        let gap = 8.0;
        let grid_w = PALETTE_COLS as f32 * cell + (PALETTE_COLS - 1) as f32 * gap;
        let x0 = panel[0] + (panel[2] - grid_w) * 0.5;
        let y0 = panel[1] + 82.0;
        let col = local_index % PALETTE_COLS;
        let row = local_index / PALETTE_COLS;
        [
            x0 + col as f32 * (cell + gap),
            y0 + row as f32 * (cell + gap),
            cell,
            cell,
        ]
    }

    fn page_bounds(&mut self, total: usize) -> (usize, usize, usize) {
        let page_count = total.max(1).div_ceil(PAGE_SIZE);
        self.palette_page = self.palette_page.min(page_count - 1);
        let start = self.palette_page * PAGE_SIZE;
        let len = total.saturating_sub(start).min(PAGE_SIZE);
        if len > 0 {
            self.palette_index = self.palette_index.min(len - 1);
        } else {
            self.palette_index = 0;
        }
        (page_count, start, len)
    }

    fn update_palette(
        &mut self,
        events: &[MenuEvent],
        viewport: [i32; 2],
        palette: &[PaletteEntry],
    ) -> Option<MenuCommand> {
        let (page_count, mut start, mut len) = self.page_bounds(palette.len());
        let (prev_btn, next_btn) = Self::palette_page_buttons(viewport);
        for &ev in events {
            match ev {
                MenuEvent::Left => {
                    if len == 0 {
                        continue;
                    }
                    if self.palette_index == 0 && page_count > 1 {
                        self.palette_page = (self.palette_page + page_count - 1) % page_count;
                        (_, start, len) = self.page_bounds(palette.len());
                        self.palette_index = len.saturating_sub(1);
                    } else {
                        self.palette_index = (self.palette_index + len - 1) % len;
                    }
                }
                MenuEvent::Right => {
                    if len == 0 {
                        continue;
                    }
                    if self.palette_index + 1 >= len && page_count > 1 {
                        self.palette_page = (self.palette_page + 1) % page_count;
                        (_, start, len) = self.page_bounds(palette.len());
                        self.palette_index = 0;
                    } else {
                        self.palette_index = (self.palette_index + 1) % len;
                    }
                }
                MenuEvent::Up if len > 0 => {
                    if self.palette_index >= PALETTE_COLS {
                        self.palette_index -= PALETTE_COLS;
                    } else if page_count > 1 {
                        self.palette_page = (self.palette_page + page_count - 1) % page_count;
                        (_, start, len) = self.page_bounds(palette.len());
                        self.palette_index = len.saturating_sub(1);
                    }
                }
                MenuEvent::Down if len > 0 => {
                    if self.palette_index + PALETTE_COLS < len {
                        self.palette_index += PALETTE_COLS;
                    } else if page_count > 1 {
                        self.palette_page = (self.palette_page + 1) % page_count;
                        (_, start, len) = self.page_bounds(palette.len());
                        self.palette_index = 0;
                    }
                }
                MenuEvent::Back => {
                    self.active = ActiveMenu::None;
                    return Some(MenuCommand::Resume);
                }
                MenuEvent::Confirm => {
                    if let Some(entry) = palette.get(start + self.palette_index) {
                        self.active = ActiveMenu::None;
                        return Some(MenuCommand::PickItem {
                            item_id: entry.item_id.clone(),
                            creative_network_id: entry.creative_network_id,
                            count: entry.count,
                        });
                    }
                }
                MenuEvent::Click([mx, my]) => {
                    if page_count > 1 && point_in_rect(mx, my, prev_btn) {
                        self.palette_page = (self.palette_page + page_count - 1) % page_count;
                        (_, start, len) = self.page_bounds(palette.len());
                        continue;
                    }
                    if page_count > 1 && point_in_rect(mx, my, next_btn) {
                        self.palette_page = (self.palette_page + 1) % page_count;
                        (_, start, len) = self.page_bounds(palette.len());
                        continue;
                    }
                    for local in 0..len {
                        let r = Self::palette_cell_rect(viewport, local);
                        if point_in_rect(mx, my, r)
                            && let Some(entry) = palette.get(start + local)
                        {
                            self.palette_index = local;
                            self.active = ActiveMenu::None;
                            return Some(MenuCommand::PickItem {
                                item_id: entry.item_id.clone(),
                                creative_network_id: entry.creative_network_id,
                                count: entry.count,
                            });
                        }
                    }
                }
                MenuEvent::Up | MenuEvent::Down => {}
            }
        }
        None
    }

    /// Draws the active Pause Menu or paginated Creative Block Picker over the 3D scene.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        ui: &mut Ui2dRenderer,
        hud: &HudAssets,
        viewport: [i32; 2],
        mouse_pos: [f32; 2],
        is_creative: bool,
        local_world: bool,
        selected_slot: u8,
        palette: &[PaletteEntry],
    ) {
        if !self.is_open() {
            return;
        }
        let w = viewport[0].max(1) as f32;
        let h = viewport[1].max(1) as f32;
        ui.rect(gl, [0.0, 0.0, w, h], [0.02, 0.03, 0.05, 0.62]);

        match self.active {
            ActiveMenu::None => {}
            ActiveMenu::Pause => {
                let has_palette = !palette.is_empty();
                let count = Self::pause_item_count(local_world, has_palette);
                let panel = [w * 0.5 - 230.0, h * 0.5 - 195.0, 460.0, 390.0];
                ui.rect(gl, panel, [0.11, 0.12, 0.14, 0.94]);
                ui.rect_outline(gl, panel, 3.0, [0.46, 0.48, 0.52, 0.95]);
                ui.text_centered(
                    gl,
                    "GAME MENU",
                    w * 0.5,
                    panel[1] + 22.0,
                    3.0,
                    [1.0, 1.0, 1.0, 1.0],
                );

                let mode_label = if is_creative {
                    "MODE: CREATIVE -> SURVIVAL"
                } else {
                    "MODE: SURVIVAL -> CREATIVE"
                };
                let time_label = format!("TIME: SET {}", TIME_PRESETS[self.time_preset_index].0);
                let labels: Vec<&str> = if local_world {
                    vec![
                        "BACK TO GAME",
                        "BLOCK PALETTE (E)",
                        mode_label,
                        &time_label,
                        "SAVE AND QUIT",
                    ]
                } else if has_palette {
                    vec!["BACK TO GAME", "BLOCK PALETTE (E)", "DISCONNECT AND QUIT"]
                } else {
                    vec!["BACK TO GAME", "DISCONNECT AND QUIT"]
                };

                for (idx, label) in labels.iter().enumerate() {
                    let rect = Self::pause_button_rect(viewport, idx, count);
                    let hovered = point_in_rect(mouse_pos[0], mouse_pos[1], rect);
                    let focused = idx == self.pause_index || hovered;
                    let bg = if focused {
                        [0.24, 0.48, 0.24, 0.96]
                    } else {
                        [0.24, 0.25, 0.28, 0.94]
                    };
                    let border = if focused {
                        [0.88, 0.96, 0.88, 1.0]
                    } else {
                        [0.42, 0.44, 0.48, 0.9]
                    };
                    ui.rect(gl, rect, bg);
                    ui.rect_outline(gl, rect, 2.0, border);
                    ui.text_centered(
                        gl,
                        label,
                        rect[0] + rect[2] * 0.5,
                        rect[1] + (rect[3] - 14.0) * 0.5,
                        2.0,
                        [1.0, 1.0, 1.0, 1.0],
                    );
                }
            }
            ActiveMenu::Palette => {
                let panel = Self::palette_panel(viewport);
                let (page_count, start, len) = self.page_bounds(palette.len());
                let (prev_btn, next_btn) = Self::palette_page_buttons(viewport);
                ui.rect(gl, panel, [0.12, 0.13, 0.15, 0.95]);
                ui.rect_outline(gl, panel, 3.0, [0.52, 0.54, 0.58, 0.95]);
                let title = format!("PICK BLOCK FOR SLOT {}", selected_slot + 1);
                ui.text_centered(
                    gl,
                    &title,
                    w * 0.5,
                    panel[1] + 12.0,
                    2.5,
                    [1.0, 1.0, 1.0, 1.0],
                );

                // Page controls
                let page_label = format!("PAGE {} / {}", self.palette_page + 1, page_count);
                ui.text_centered(
                    gl,
                    &page_label,
                    w * 0.5,
                    panel[1] + 49.0,
                    2.0,
                    [0.85, 0.88, 0.92, 0.95],
                );
                if page_count > 1 {
                    for (btn, text) in [(prev_btn, "< PREV"), (next_btn, "NEXT >")] {
                        let hov = point_in_rect(mouse_pos[0], mouse_pos[1], btn);
                        ui.rect(
                            gl,
                            btn,
                            if hov {
                                [0.24, 0.48, 0.24, 0.96]
                            } else {
                                [0.22, 0.24, 0.28, 0.94]
                            },
                        );
                        ui.rect_outline(gl, btn, 2.0, [0.5, 0.52, 0.58, 0.95]);
                        ui.text_centered(
                            gl,
                            text,
                            btn[0] + btn[2] * 0.5,
                            btn[1] + 7.0,
                            2.0,
                            [1.0, 1.0, 1.0, 1.0],
                        );
                    }
                }

                if len == 0 {
                    ui.text_centered(
                        gl,
                        "NO CREATIVE CATALOG AVAILABLE",
                        w * 0.5,
                        panel[1] + panel[3] * 0.5,
                        2.0,
                        [0.82, 0.84, 0.88, 0.9],
                    );
                    return;
                }

                let mut focused_label = palette
                    .get(start + self.palette_index)
                    .map(|e| e.label.as_str())
                    .unwrap_or("");
                for local in 0..len {
                    let entry = &palette[start + local];
                    let rect = Self::palette_cell_rect(viewport, local);
                    let hovered = point_in_rect(mouse_pos[0], mouse_pos[1], rect);
                    if hovered {
                        focused_label = entry.label.as_str();
                    }
                    let selected = local == self.palette_index || hovered;
                    let bg = if selected {
                        [0.26, 0.50, 0.26, 0.95]
                    } else {
                        [0.20, 0.21, 0.24, 0.92]
                    };
                    ui.rect(gl, rect, bg);
                    ui.rect_outline(
                        gl,
                        rect,
                        if selected { 3.0 } else { 2.0 },
                        if selected {
                            [1.0, 1.0, 0.9, 1.0]
                        } else {
                            [0.36, 0.38, 0.42, 0.9]
                        },
                    );
                    let icon_rect = [
                        rect[0] + 10.0,
                        rect[1] + 10.0,
                        rect[2] - 20.0,
                        rect[3] - 20.0,
                    ];
                    if !ui.draw_item_icon(
                        gl,
                        hud.icons.as_ref(),
                        &entry.item_id,
                        entry.metadata,
                        icon_rect,
                    ) {
                        ui.rect(gl, icon_rect, item_accent_color(&entry.item_id));
                        ui.rect_outline(gl, icon_rect, 2.0, [0.06, 0.06, 0.06, 0.85]);
                    }
                }
                ui.text_centered(
                    gl,
                    focused_label,
                    w * 0.5,
                    panel[1] + panel[3] - 32.0,
                    2.5,
                    [1.0, 0.98, 0.72, 1.0],
                );
            }
        }
    }
}

fn point_in_rect(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_selection_returns_pick_command_and_closes() {
        let entries = vec![
            PaletteEntry {
                label: "FIRST".into(),
                item_id: "test:first".into(),
                metadata: 0,
                creative_network_id: Some(1),
                count: 64,
            },
            PaletteEntry {
                label: "SECOND".into(),
                item_id: "test:second".into(),
                metadata: 0,
                creative_network_id: Some(2),
                count: 64,
            },
        ];
        let mut menu = MenuState::default();
        menu.toggle_palette();
        assert_eq!(menu.active, ActiveMenu::Palette);
        let cmd = menu.update(
            &[MenuEvent::Right, MenuEvent::Confirm],
            [1280, 720],
            true,
            &entries,
        );
        assert_eq!(
            cmd,
            Some(MenuCommand::PickItem {
                item_id: "test:second".into(),
                creative_network_id: Some(2),
                count: 64,
            })
        );
        assert_eq!(menu.active, ActiveMenu::None);
    }
}
