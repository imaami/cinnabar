//! TV-friendly pause menu for keyboard, mouse, or gamepad.

use crate::gles::ui::Ui2dRenderer;
use crate::input::MenuEvent;

/// Action returned to the live session loop when a menu item is triggered.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MenuCommand {
    Resume,
    /// Closes the menu and opens the inventory.
    OpenInventory,
    ToggleGameMode,
    SetAlwaysDay(bool),
    /// Lets it rain and storm from time to time, or never.
    SetWeather(bool),
    /// Sets the time of day to one of [`TIMES`] and lets it run on.
    SetTime(&'static str),
    SetBrightness(u8),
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
    /// It rains and storms from time to time.
    pub weather: bool,
    pub brightness: u8,
}

/// One row of the pause menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PauseRow {
    Resume,
    Inventory,
    GameMode,
    AlwaysDay,
    Weather,
    Time,
    Brightness,
    Quit,
}

impl PauseView {
    fn rows(self) -> &'static [PauseRow] {
        use PauseRow::*;
        if self.local_world {
            &[
                Resume, Inventory, GameMode, AlwaysDay, Weather, Time, Brightness, Quit,
            ]
        } else {
            &[Resume, Inventory, Brightness, Quit]
        }
    }

    fn label(self, row: PauseRow) -> String {
        match row {
            PauseRow::Resume => "BACK TO GAME".into(),
            PauseRow::Inventory => "INVENTORY (E)".into(),
            PauseRow::GameMode if self.creative => "MODE: CREATIVE -> SURVIVAL".into(),
            PauseRow::GameMode => "MODE: SURVIVAL -> CREATIVE".into(),
            PauseRow::AlwaysDay if self.always_day => "ALWAYS DAY: ON".into(),
            PauseRow::AlwaysDay => "ALWAYS DAY: OFF".into(),
            PauseRow::Weather if self.weather => "RAIN AND STORMS: ON".into(),
            PauseRow::Weather => "RAIN AND STORMS: OFF".into(),
            PauseRow::Time => String::new(),
            PauseRow::Brightness => format!("BRIGHTNESS: {}%", self.brightness),
            PauseRow::Quit if self.local_world => "SAVE AND QUIT".into(),
            PauseRow::Quit => "DISCONNECT AND QUIT".into(),
        }
    }
}

/// Owns the pause menu's focus, hover and command dispatch.
#[derive(Default)]
pub struct MenuState {
    open: bool,
    pause_index: usize,
    /// The focused one of [`TIMES`].
    time_index: usize,
    /// Where the pointer last moved the focus from.
    pointer: Option<[f32; 2]>,
}

impl MenuState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle_pause(&mut self) {
        self.open = !self.open;
        if self.open {
            self.pause_index = 0;
        }
    }

    /// Processes keyboard/gamepad/mouse menu events and returns any triggered command. `pointer`
    /// is where a visible mouse pointer stands.
    pub fn update(
        &mut self,
        events: &[MenuEvent],
        pointer: Option<[f32; 2]>,
        viewport: [i32; 2],
        view: PauseView,
    ) -> Option<MenuCommand> {
        if !self.open {
            return None;
        }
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
                self.open = false;
                MenuCommand::Resume
            }
            PauseRow::Inventory => {
                self.open = false;
                MenuCommand::OpenInventory
            }
            PauseRow::GameMode => MenuCommand::ToggleGameMode,
            PauseRow::AlwaysDay => MenuCommand::SetAlwaysDay(!view.always_day),
            PauseRow::Weather => MenuCommand::SetWeather(!view.weather),
            PauseRow::Time => MenuCommand::SetTime(TIMES[self.time_index]),
            // A controller's confirm button climbs to full and starts over.
            PauseRow::Brightness if view.brightness >= 100 => MenuCommand::SetBrightness(0),
            PauseRow::Brightness => return self.step(row, true, view),
            PauseRow::Quit => MenuCommand::Quit,
        })
    }

    /// Draws the open menu over the 3D scene.
    pub fn draw(
        &self,
        gl: &glow::Context,
        ui: &mut Ui2dRenderer,
        viewport: [i32; 2],
        view: PauseView,
    ) {
        if !self.open {
            return;
        }
        let [w, h] = viewport.map(|side| side.max(1) as f32);
        let rows = view.rows();
        // The world shows undimmed while its brightness is being set.
        if rows.get(self.pause_index) != Some(&PauseRow::Brightness) {
            ui.rect(gl, [0.0, 0.0, w, h], [0.02, 0.03, 0.05, 0.62]);
        }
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
        weather: true,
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
            let command =
                paused_at(PauseRow::AlwaysDay).update(&[MenuEvent::Confirm], None, SCREEN, view);
            assert_eq!(command, Some(MenuCommand::SetAlwaysDay(!always_day)));
        }
    }

    #[test]
    fn rain_and_storms_turn_off_and_on() {
        for weather in [false, true] {
            let view = PauseView { weather, ..VIEW };
            let click = MenuEvent::Click(center(PauseRow::Weather));
            let command = paused_at(PauseRow::Resume).update(&[click], None, SCREEN, view);
            assert_eq!(command, Some(MenuCommand::SetWeather(!weather)));
        }
    }

    #[test]
    fn every_time_of_day_is_reached_by_buttons_and_by_pointer() {
        let count = VIEW.rows().len();
        for (index, name) in TIMES.into_iter().enumerate() {
            let mut events = vec![MenuEvent::Right; index];
            events.push(MenuEvent::Confirm);
            let command = paused_at(PauseRow::Time).update(&events, None, SCREEN, VIEW);
            assert_eq!(command, Some(MenuCommand::SetTime(name)));

            let mut menu = paused_at(PauseRow::Time);
            let row = MenuState::pause_row_rect(SCREEN, menu.pause_index, count);
            let [x, y, w, h] = MenuState::time_rect(row, index);
            let click = MenuEvent::Click([x + w * 0.5, y + h * 0.5]);
            let command = menu.update(&[click], None, SCREEN, VIEW);
            assert_eq!(command, Some(MenuCommand::SetTime(name)));
        }
    }

    #[test]
    fn brightness_slides_between_dark_and_full() {
        let set = |brightness, event| {
            let view = PauseView { brightness, ..VIEW };
            paused_at(PauseRow::Brightness).update(&[event], None, SCREEN, view)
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
        menu.update(&[], pointer, SCREEN, VIEW);
        assert_eq!(VIEW.rows()[menu.pause_index], PauseRow::GameMode);

        menu.update(&[MenuEvent::Down], pointer, SCREEN, VIEW);
        menu.update(&[], pointer, SCREEN, VIEW);
        assert_eq!(VIEW.rows()[menu.pause_index], PauseRow::AlwaysDay);

        menu.update(&[], Some(center(PauseRow::Quit)), SCREEN, VIEW);
        assert_eq!(VIEW.rows()[menu.pause_index], PauseRow::Quit);
    }

    #[test]
    fn the_menu_fits_the_screen_and_remote_worlds_keep_their_rules() {
        let remote = PauseView {
            local_world: false,
            ..VIEW
        };
        for row in VIEW.rows() {
            let rule = matches!(
                row,
                PauseRow::GameMode | PauseRow::AlwaysDay | PauseRow::Weather | PauseRow::Time
            );
            assert_eq!(remote.rows().contains(row), !rule, "{row:?}");
        }
        let count = VIEW.rows().len();
        let last = MenuState::pause_row_rect(SCREEN, count - 1, count);
        assert!(last[1] + last[3] < SCREEN[1] as f32);
        assert!(MenuState::pause_row_rect(SCREEN, 0, count)[1] > 64.0);
    }

    #[test]
    fn the_inventory_opens_in_place_of_the_menu() {
        let mut menu = paused_at(PauseRow::Inventory);
        let command = menu.update(&[MenuEvent::Confirm], None, SCREEN, VIEW);
        assert_eq!(command, Some(MenuCommand::OpenInventory));
        assert!(!menu.is_open());
    }
}
