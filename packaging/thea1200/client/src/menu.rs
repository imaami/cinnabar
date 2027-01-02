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
    SetAlwaysDay(bool),
    /// Sets the time of day to one of [`TIMES`] and lets it run on.
    SetTime(&'static str),
    SetBrightness(u8),
    PickItem {
        item_id: String,
        creative_network_id: Option<u32>,
        count: u16,
    },
    Quit,
}

/// The times of day the menu offers, by their `/time set` names.
const TIMES: [&str; 4] = ["day", "noon", "sunset", "night"];
const BRIGHTNESS_STEP: u8 = 10;

/// What the pause menu shows the state of.
#[derive(Clone, Copy, Debug)]
pub struct PauseView {
    /// The world runs on this console, so the player may change its rules.
    pub local_world: bool,
    pub creative: bool,
    pub always_day: bool,
    pub brightness: u8,
}

/// One row of the pause menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PauseRow {
    Resume,
    Items,
    GameMode,
    AlwaysDay,
    Time,
    Brightness,
    Quit,
}

impl PauseView {
    fn rows(self) -> &'static [PauseRow] {
        use PauseRow::*;
        if self.local_world {
            &[Resume, Items, GameMode, AlwaysDay, Time, Brightness, Quit]
        } else {
            &[Resume, Items, Brightness, Quit]
        }
    }

    fn label(self, row: PauseRow) -> String {
        match row {
            PauseRow::Resume => "BACK TO GAME".into(),
            PauseRow::Items => "BLOCK PALETTE (E)".into(),
            PauseRow::GameMode if self.creative => "MODE: CREATIVE -> SURVIVAL".into(),
            PauseRow::GameMode => "MODE: SURVIVAL -> CREATIVE".into(),
            PauseRow::AlwaysDay if self.always_day => "ALWAYS DAY: ON".into(),
            PauseRow::AlwaysDay => "ALWAYS DAY: OFF".into(),
            PauseRow::Time => String::new(),
            PauseRow::Brightness => format!("BRIGHTNESS: {}%", self.brightness),
            PauseRow::Quit if self.local_world => "SAVE AND QUIT".into(),
            PauseRow::Quit => "DISCONNECT AND QUIT".into(),
        }
    }
}

/// Owns Pause Menu and paginated Block Picker focus, hover and command dispatch.
#[derive(Default)]
pub struct MenuState {
    pub active: ActiveMenu,
    pause_index: usize,
    /// The focused one of [`TIMES`].
    time_index: usize,
    /// Where the pointer last moved the focus from.
    pointer: Option<[f32; 2]>,
    palette_index: usize,
    palette_page: usize,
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

    /// Processes keyboard/gamepad/mouse menu events and returns any triggered command. `pointer`
    /// is where a visible mouse pointer stands.
    pub fn update(
        &mut self,
        events: &[MenuEvent],
        pointer: Option<[f32; 2]>,
        viewport: [i32; 2],
        view: PauseView,
        palette: &[PaletteEntry],
    ) -> Option<MenuCommand> {
        match self.active {
            ActiveMenu::None => None,
            ActiveMenu::Pause => self.update_pause(events, pointer, viewport, view),
            ActiveMenu::Palette => self.update_palette(events, viewport, palette),
        }
    }

    fn pause_row_rect(viewport: [i32; 2], index: usize, count: usize) -> [f32; 4] {
        let [w, h] = viewport.map(|side| side.max(1) as f32);
        let [width, height, gap] = [400.0, 46.0, 10.0];
        let total = count as f32 * (height + gap) - gap;
        let top = (h - total) * 0.5 + 24.0;
        [
            (w - width) * 0.5,
            top + index as f32 * (height + gap),
            width,
            height,
        ]
    }

    /// The button of [`TIMES`] `index` inside the time row.
    fn time_rect(row: [f32; 4], index: usize) -> [f32; 4] {
        let gap = 6.0;
        let count = TIMES.len() as f32;
        let width = (row[2] - gap * (count - 1.0)) / count;
        [row[0] + index as f32 * (width + gap), row[1], width, row[3]]
    }

    /// Moves the focus to the row, and time of day, at a point.
    fn focus_at(&mut self, [x, y]: [f32; 2], viewport: [i32; 2], rows: &[PauseRow]) -> bool {
        let Some(index) = (0..rows.len())
            .find(|index| point_in_rect(x, y, Self::pause_row_rect(viewport, *index, rows.len())))
        else {
            return false;
        };
        self.pause_index = index;
        if rows[index] != PauseRow::Time {
            return true;
        }
        let row = Self::pause_row_rect(viewport, index, rows.len());
        let Some(time) =
            (0..TIMES.len()).find(|time| point_in_rect(x, y, Self::time_rect(row, *time)))
        else {
            return false;
        };
        self.time_index = time;
        true
    }

    fn update_pause(
        &mut self,
        events: &[MenuEvent],
        pointer: Option<[f32; 2]>,
        viewport: [i32; 2],
        view: PauseView,
    ) -> Option<MenuCommand> {
        let rows = view.rows();
        self.pause_index = self.pause_index.min(rows.len() - 1);
        if pointer != self.pointer {
            self.pointer = pointer;
            if let Some(point) = pointer {
                self.focus_at(point, viewport, rows);
            }
        }
        for &event in events {
            let row = rows[self.pause_index];
            let command = match event {
                MenuEvent::Up => {
                    self.pause_index = (self.pause_index + rows.len() - 1) % rows.len();
                    None
                }
                MenuEvent::Down => {
                    self.pause_index = (self.pause_index + 1) % rows.len();
                    None
                }
                MenuEvent::Left => self.step(row, false, view),
                MenuEvent::Right => self.step(row, true, view),
                MenuEvent::Back => self.activate(PauseRow::Resume, view),
                MenuEvent::Confirm => self.activate(row, view),
                MenuEvent::Click(point) => {
                    if !self.focus_at(point, viewport, rows) {
                        continue;
                    }
                    match rows[self.pause_index] {
                        PauseRow::Brightness => {
                            let bar = Self::pause_row_rect(viewport, self.pause_index, rows.len());
                            Some(MenuCommand::SetBrightness(brightness_at(bar, point[0])))
                        }
                        row => self.activate(row, view),
                    }
                }
            };
            if command.is_some() {
                return command;
            }
        }
        None
    }

    /// Moves a row's own value to the left or right.
    fn step(&mut self, row: PauseRow, forward: bool, view: PauseView) -> Option<MenuCommand> {
        match row {
            PauseRow::Time => {
                let step = if forward { 1 } else { TIMES.len() - 1 };
                self.time_index = (self.time_index + step) % TIMES.len();
                None
            }
            PauseRow::Brightness => {
                let brightness = if forward {
                    (view.brightness + BRIGHTNESS_STEP).min(100)
                } else {
                    view.brightness.saturating_sub(BRIGHTNESS_STEP)
                };
                Some(MenuCommand::SetBrightness(brightness))
            }
            _ => None,
        }
    }

    fn activate(&mut self, row: PauseRow, view: PauseView) -> Option<MenuCommand> {
        Some(match row {
            PauseRow::Resume => {
                self.active = ActiveMenu::None;
                MenuCommand::Resume
            }
            PauseRow::Items => {
                self.active = ActiveMenu::Palette;
                MenuCommand::OpenPalette
            }
            PauseRow::GameMode => MenuCommand::ToggleGameMode,
            PauseRow::AlwaysDay => MenuCommand::SetAlwaysDay(!view.always_day),
            PauseRow::Time => MenuCommand::SetTime(TIMES[self.time_index]),
            // A controller's confirm button climbs to full and starts over.
            PauseRow::Brightness if view.brightness >= 100 => MenuCommand::SetBrightness(0),
            PauseRow::Brightness => return self.step(row, true, view),
            PauseRow::Quit => MenuCommand::Quit,
        })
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
        view: PauseView,
        selected_slot: u8,
        palette: &[PaletteEntry],
    ) {
        if !self.is_open() {
            return;
        }
        let w = viewport[0].max(1) as f32;
        let h = viewport[1].max(1) as f32;
        // The world shows undimmed while its brightness is being set.
        if self.active != ActiveMenu::Pause
            || view.rows().get(self.pause_index) != Some(&PauseRow::Brightness)
        {
            ui.rect(gl, [0.0, 0.0, w, h], [0.02, 0.03, 0.05, 0.62]);
        }

        match self.active {
            ActiveMenu::None => {}
            ActiveMenu::Pause => {
                let rows = view.rows();
                let first = Self::pause_row_rect(viewport, 0, rows.len());
                let last = Self::pause_row_rect(viewport, rows.len() - 1, rows.len());
                let top = first[1] - 64.0;
                let panel = [
                    first[0] - 40.0,
                    top,
                    first[2] + 80.0,
                    last[1] + last[3] + 28.0 - top,
                ];
                ui.rect(gl, panel, [0.11, 0.12, 0.14, 0.94]);
                ui.rect_outline(gl, panel, 3.0, [0.46, 0.48, 0.52, 0.95]);
                let title_y = panel[1] + 22.0;
                ui.text_centered(gl, "GAME MENU", w * 0.5, title_y, 3.0, [1.0; 4]);

                for (index, &row) in rows.iter().enumerate() {
                    let rect = Self::pause_row_rect(viewport, index, rows.len());
                    let focused = index == self.pause_index;
                    if row == PauseRow::Time {
                        for (time, name) in TIMES.iter().enumerate() {
                            let focused = focused && time == self.time_index;
                            let rect = Self::time_rect(rect, time);
                            draw_button(gl, ui, rect, &name.to_ascii_uppercase(), focused, 1.0);
                        }
                        continue;
                    }
                    let fill = match row {
                        PauseRow::Brightness => f32::from(view.brightness) / 100.0,
                        _ => 1.0,
                    };
                    draw_button(gl, ui, rect, &view.label(row), focused, fill);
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

/// Draws one pause menu button; a slider's `fill` is the part of it that is lit.
fn draw_button(
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    rect: [f32; 4],
    label: &str,
    focused: bool,
    fill: f32,
) {
    let (lit, border) = if focused {
        ([0.24, 0.48, 0.24, 0.96], [0.88, 0.96, 0.88, 1.0])
    } else {
        ([0.24, 0.25, 0.28, 0.94], [0.42, 0.44, 0.48, 0.9])
    };
    ui.rect(gl, rect, [0.07, 0.08, 0.09, 0.96]);
    ui.rect(gl, [rect[0], rect[1], rect[2] * fill, rect[3]], lit);
    ui.rect_outline(gl, rect, 2.0, border);
    let center = rect[0] + rect[2] * 0.5;
    let top = rect[1] + (rect[3] - 14.0) * 0.5;
    ui.text_centered(gl, label, center, top, 2.0, [1.0; 4]);
}

/// The brightness a click at `x` on the slider `bar` sets.
fn brightness_at(bar: [f32; 4], x: f32) -> u8 {
    let steps = 100.0 / f32::from(BRIGHTNESS_STEP);
    ((x - bar[0]) / bar[2] * steps).round().clamp(0.0, steps) as u8 * BRIGHTNESS_STEP
}

fn point_in_rect(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: [i32; 2] = [1280, 720];
    const VIEW: PauseView = PauseView {
        local_world: true,
        creative: false,
        always_day: false,
        brightness: 50,
    };

    /// The pause menu, opened and focused on `row`.
    fn paused_at(row: PauseRow) -> MenuState {
        let mut menu = MenuState::default();
        menu.toggle_pause();
        menu.pause_index = VIEW.rows().iter().position(|at| *at == row).unwrap();
        menu
    }

    fn center(row: PauseRow) -> [f32; 2] {
        let rows = VIEW.rows();
        let index = rows.iter().position(|at| *at == row).unwrap();
        let [x, y, w, h] = MenuState::pause_row_rect(SCREEN, index, rows.len());
        [x + w * 0.5, y + h * 0.5]
    }

    #[test]
    fn always_day_turns_on_and_off() {
        for always_day in [false, true] {
            let view = PauseView { always_day, ..VIEW };
            let command = paused_at(PauseRow::AlwaysDay).update(
                &[MenuEvent::Confirm],
                None,
                SCREEN,
                view,
                &[],
            );
            assert_eq!(command, Some(MenuCommand::SetAlwaysDay(!always_day)));
        }
    }

    #[test]
    fn every_time_of_day_is_reached_by_buttons_and_by_pointer() {
        let count = VIEW.rows().len();
        for (index, name) in TIMES.into_iter().enumerate() {
            let mut events = vec![MenuEvent::Right; index];
            events.push(MenuEvent::Confirm);
            let command = paused_at(PauseRow::Time).update(&events, None, SCREEN, VIEW, &[]);
            assert_eq!(command, Some(MenuCommand::SetTime(name)));

            let mut menu = paused_at(PauseRow::Time);
            let row = MenuState::pause_row_rect(SCREEN, menu.pause_index, count);
            let [x, y, w, h] = MenuState::time_rect(row, index);
            let click = MenuEvent::Click([x + w * 0.5, y + h * 0.5]);
            let command = menu.update(&[click], None, SCREEN, VIEW, &[]);
            assert_eq!(command, Some(MenuCommand::SetTime(name)));
        }
    }

    #[test]
    fn brightness_slides_between_dark_and_full() {
        let set = |brightness, event| {
            let view = PauseView { brightness, ..VIEW };
            paused_at(PauseRow::Brightness).update(&[event], None, SCREEN, view, &[])
        };
        for (from, event, to) in [
            (50, MenuEvent::Right, 60),
            (50, MenuEvent::Left, 40),
            (100, MenuEvent::Right, 100),
            (0, MenuEvent::Left, 0),
            (100, MenuEvent::Confirm, 0),
            (20, MenuEvent::Click(center(PauseRow::Brightness)), 50),
        ] {
            assert_eq!(
                set(from, event),
                Some(MenuCommand::SetBrightness(to)),
                "{from}"
            );
        }
    }

    /// A pointer resting on a row used to light it beside the row the buttons had moved to.
    #[test]
    fn a_resting_pointer_gives_the_focus_back_to_the_buttons() {
        let mut menu = MenuState::default();
        menu.toggle_pause();
        let pointer = Some(center(PauseRow::GameMode));
        menu.update(&[], pointer, SCREEN, VIEW, &[]);
        assert_eq!(VIEW.rows()[menu.pause_index], PauseRow::GameMode);

        menu.update(&[MenuEvent::Down], pointer, SCREEN, VIEW, &[]);
        menu.update(&[], pointer, SCREEN, VIEW, &[]);
        assert_eq!(VIEW.rows()[menu.pause_index], PauseRow::AlwaysDay);

        menu.update(&[], Some(center(PauseRow::Quit)), SCREEN, VIEW, &[]);
        assert_eq!(VIEW.rows()[menu.pause_index], PauseRow::Quit);
    }

    #[test]
    fn the_menu_fits_the_screen_and_remote_worlds_keep_their_rules() {
        let remote = PauseView {
            local_world: false,
            ..VIEW
        };
        for row in [PauseRow::GameMode, PauseRow::AlwaysDay, PauseRow::Time] {
            assert!(!remote.rows().contains(&row));
        }
        let count = VIEW.rows().len();
        let last = MenuState::pause_row_rect(SCREEN, count - 1, count);
        assert!(last[1] + last[3] < SCREEN[1] as f32);
        assert!(MenuState::pause_row_rect(SCREEN, 0, count)[1] > 64.0);
    }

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
            None,
            SCREEN,
            VIEW,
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
