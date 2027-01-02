//! Pure UI state machine for the graphical Title Screen and World Picker.

use super::draw::{
    confirm_button_rect, home_button_rect, point_in_rect, world_row_delete_rect, world_row_rect,
    worlds_action_rect, worlds_page_rects,
};
use crate::cli::LocalGameMode;
use crate::input::MenuEvent;
use crate::worlds::{WorldEntry, create_world, delete_world, scan_worlds, touch_world};
use std::path::PathBuf;

const WORLDS_PER_PAGE: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Screen {
    Home,
    Worlds,
    ConfirmDelete { world_index: usize },
}

pub(super) enum StepAction {
    None,
    ClickSound,
    Launch(WorldEntry),
    Quit,
}

pub(super) struct LauncherState {
    pub screen: Screen,
    worlds_root: PathBuf,
    pub worlds: Vec<WorldEntry>,
    pub home_focus: usize,
    pub worlds_focus: usize,
    pub selected_world: usize,
    pub worlds_page: usize,
    pub confirm_focus: usize,
    pub status_notice: Option<String>,
}

impl LauncherState {
    pub(super) fn new(worlds_root: PathBuf, initial_notice: Option<String>) -> Self {
        let worlds = scan_worlds(&worlds_root);
        Self {
            screen: Screen::Home,
            worlds_root,
            worlds,
            home_focus: 0,
            worlds_focus: 0,
            selected_world: 0,
            worlds_page: 0,
            confirm_focus: 0,
            status_notice: initial_notice,
        }
    }

    fn reload_worlds(&mut self) {
        self.worlds = scan_worlds(&self.worlds_root);
        let max_focus = self.page_slice().1 + 3;
        self.worlds_focus = self.worlds_focus.min(max_focus);
        self.selected_world = self.selected_world.min(self.worlds.len().saturating_sub(1));
        self.worlds_page = self.worlds_page.min(self.worlds_page_count() - 1);
    }

    pub(super) fn worlds_page_count(&self) -> usize {
        self.worlds.len().max(1).div_ceil(WORLDS_PER_PAGE)
    }

    pub(super) fn page_slice(&self) -> (usize, usize) {
        let start = self.worlds_page * WORLDS_PER_PAGE;
        let len = self.worlds.len().saturating_sub(start).min(WORLDS_PER_PAGE);
        (start, len)
    }

    pub(super) fn handle_events(&mut self, events: &[MenuEvent], viewport: [i32; 2]) -> StepAction {
        let mut action = StepAction::None;
        for &ev in events {
            let next = match self.screen {
                Screen::Home => self.update_home(ev, viewport),
                Screen::Worlds => self.update_worlds(ev, viewport),
                Screen::ConfirmDelete { world_index } => {
                    self.update_confirm(ev, viewport, world_index)
                }
            };
            match next {
                StepAction::Launch(_) | StepAction::Quit => return next,
                StepAction::ClickSound => action = StepAction::ClickSound,
                StepAction::None => {}
            }
        }
        action
    }

    fn update_home(&mut self, ev: MenuEvent, viewport: [i32; 2]) -> StepAction {
        const COUNT: usize = 3;
        match ev {
            MenuEvent::Up => {
                self.home_focus = (self.home_focus + COUNT - 1) % COUNT;
                StepAction::ClickSound
            }
            MenuEvent::Down => {
                self.home_focus = (self.home_focus + 1) % COUNT;
                StepAction::ClickSound
            }
            MenuEvent::Back => StepAction::Quit,
            MenuEvent::Confirm => self.activate_home(self.home_focus),
            MenuEvent::Click([mx, my]) => {
                for idx in 0..COUNT {
                    if point_in_rect(mx, my, home_button_rect(viewport, idx)) {
                        self.home_focus = idx;
                        return self.activate_home(idx);
                    }
                }
                StepAction::None
            }
            MenuEvent::Left | MenuEvent::Right => StepAction::None,
        }
    }

    fn activate_home(&mut self, idx: usize) -> StepAction {
        self.status_notice = None;
        match idx {
            0 => {
                if let Some(entry) = self.worlds.first().cloned() {
                    let _ = touch_world(&entry);
                    StepAction::Launch(entry)
                } else {
                    match create_world(&self.worlds_root, LocalGameMode::Creative, false) {
                        Ok(entry) => StepAction::Launch(entry),
                        Err(err) => {
                            self.status_notice = Some(format!("COULD NOT CREATE WORLD: {err}"));
                            StepAction::ClickSound
                        }
                    }
                }
            }
            1 => {
                self.reload_worlds();
                self.worlds_focus = 0;
                self.selected_world = 0;
                self.worlds_page = 0;
                self.screen = Screen::Worlds;
                StepAction::ClickSound
            }
            2 => StepAction::Quit,
            _ => StepAction::None,
        }
    }

    fn update_worlds(&mut self, ev: MenuEvent, viewport: [i32; 2]) -> StepAction {
        let (start, len) = self.page_slice();
        let count = len + 4;
        self.worlds_focus = self.worlds_focus.min(count - 1);
        let page_count = self.worlds_page_count();
        match ev {
            MenuEvent::Up => {
                self.worlds_focus = (self.worlds_focus + count - 1) % count;
                if self.worlds_focus < len {
                    self.selected_world = start + self.worlds_focus;
                }
                StepAction::ClickSound
            }
            MenuEvent::Down => {
                self.worlds_focus = (self.worlds_focus + 1) % count;
                if self.worlds_focus < len {
                    self.selected_world = start + self.worlds_focus;
                }
                StepAction::ClickSound
            }
            MenuEvent::Left => {
                if self.worlds_focus >= len {
                    let btn = self.worlds_focus - len;
                    self.worlds_focus = len + (btn + 3) % 4;
                } else if page_count > 1 {
                    self.worlds_page = (self.worlds_page + page_count - 1) % page_count;
                    self.worlds_focus = 0;
                    self.selected_world = self.worlds_page * WORLDS_PER_PAGE;
                }
                StepAction::ClickSound
            }
            MenuEvent::Right => {
                if self.worlds_focus >= len {
                    let btn = self.worlds_focus - len;
                    self.worlds_focus = len + (btn + 1) % 4;
                } else if page_count > 1 {
                    self.worlds_page = (self.worlds_page + 1) % page_count;
                    self.worlds_focus = 0;
                    self.selected_world = self.worlds_page * WORLDS_PER_PAGE;
                }
                StepAction::ClickSound
            }
            MenuEvent::Back => {
                self.screen = Screen::Home;
                StepAction::ClickSound
            }
            MenuEvent::Confirm => self.activate_worlds_index(self.worlds_focus, start, len),
            MenuEvent::Click([mx, my]) => {
                if page_count > 1 {
                    let (prev_r, next_r) = worlds_page_rects(viewport);
                    if point_in_rect(mx, my, prev_r) {
                        self.worlds_page = (self.worlds_page + page_count - 1) % page_count;
                        self.worlds_focus = 0;
                        self.selected_world = self.worlds_page * WORLDS_PER_PAGE;
                        return StepAction::ClickSound;
                    }
                    if point_in_rect(mx, my, next_r) {
                        self.worlds_page = (self.worlds_page + 1) % page_count;
                        self.worlds_focus = 0;
                        self.selected_world = self.worlds_page * WORLDS_PER_PAGE;
                        return StepAction::ClickSound;
                    }
                }
                for row in 0..len {
                    if point_in_rect(mx, my, world_row_delete_rect(viewport, row)) {
                        self.selected_world = start + row;
                        self.confirm_focus = 0;
                        self.screen = Screen::ConfirmDelete {
                            world_index: start + row,
                        };
                        return StepAction::ClickSound;
                    }
                    if point_in_rect(mx, my, world_row_rect(viewport, row)) {
                        self.worlds_focus = row;
                        self.selected_world = start + row;
                        return self.activate_worlds_index(row, start, len);
                    }
                }
                for btn in 0..4 {
                    if point_in_rect(mx, my, worlds_action_rect(viewport, btn)) {
                        self.worlds_focus = len + btn;
                        return self.activate_worlds_index(len + btn, start, len);
                    }
                }
                StepAction::None
            }
        }
    }

    fn activate_worlds_index(&mut self, focus: usize, start: usize, len: usize) -> StepAction {
        self.status_notice = None;
        if focus < len {
            let entry = self.worlds[start + focus].clone();
            let _ = touch_world(&entry);
            return StepAction::Launch(entry);
        }
        match focus - len {
            0 => match create_world(&self.worlds_root, LocalGameMode::Creative, false) {
                Ok(entry) => StepAction::Launch(entry),
                Err(err) => {
                    self.status_notice = Some(format!("CREATE FAILED: {err}"));
                    StepAction::ClickSound
                }
            },
            1 => match create_world(&self.worlds_root, LocalGameMode::Survival, false) {
                Ok(entry) => StepAction::Launch(entry),
                Err(err) => {
                    self.status_notice = Some(format!("CREATE FAILED: {err}"));
                    StepAction::ClickSound
                }
            },
            2 => {
                if !self.worlds.is_empty() {
                    let target = self.selected_world.min(self.worlds.len() - 1);
                    self.confirm_focus = 0;
                    self.screen = Screen::ConfirmDelete {
                        world_index: target,
                    };
                }
                StepAction::ClickSound
            }
            3 => {
                self.screen = Screen::Home;
                StepAction::ClickSound
            }
            _ => StepAction::None,
        }
    }

    fn update_confirm(
        &mut self,
        ev: MenuEvent,
        viewport: [i32; 2],
        world_index: usize,
    ) -> StepAction {
        match ev {
            MenuEvent::Left | MenuEvent::Right | MenuEvent::Up | MenuEvent::Down => {
                self.confirm_focus = 1 - self.confirm_focus;
                StepAction::ClickSound
            }
            MenuEvent::Back => {
                self.screen = Screen::Worlds;
                StepAction::ClickSound
            }
            MenuEvent::Confirm => self.activate_confirm(self.confirm_focus, world_index),
            MenuEvent::Click([mx, my]) => {
                for idx in 0..2 {
                    if point_in_rect(mx, my, confirm_button_rect(viewport, idx)) {
                        return self.activate_confirm(idx, world_index);
                    }
                }
                StepAction::None
            }
        }
    }

    fn activate_confirm(&mut self, idx: usize, world_index: usize) -> StepAction {
        if idx == 1
            && let Some(entry) = self.worlds.get(world_index).cloned()
        {
            if let Err(err) = delete_world(&self.worlds_root, &entry) {
                self.status_notice = Some(format!("DELETE FAILED: {err}"));
            }
            self.reload_worlds();
        }
        self.screen = Screen::Worlds;
        StepAction::ClickSound
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_state_navigates_and_requires_confirmation_to_delete() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("worlds");
        let _ = create_world(&root, LocalGameMode::Creative, false).expect("create");
        let mut state = LauncherState::new(root.clone(), None);
        assert_eq!(state.screen, Screen::Home);

        let _ = state.handle_events(&[MenuEvent::Down, MenuEvent::Confirm], [1280, 720]);
        assert_eq!(state.screen, Screen::Worlds);

        let _ = state.handle_events(
            &[
                MenuEvent::Down,
                MenuEvent::Right,
                MenuEvent::Right,
                MenuEvent::Confirm,
            ],
            [1280, 720],
        );
        assert!(matches!(state.screen, Screen::ConfirmDelete { .. }));
        // Default confirmation focus is CANCEL so accidental presses never erase a world.
        let _ = state.handle_events(&[MenuEvent::Confirm], [1280, 720]);
        assert_eq!(state.screen, Screen::Worlds);
        assert_eq!(scan_worlds(&root).len(), 1);
    }
}
