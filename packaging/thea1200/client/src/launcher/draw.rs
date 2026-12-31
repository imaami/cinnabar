//! Layout and GLES 3.0 rendering for the Title Screen, World Picker, and Delete Confirmation.

use super::state::{LauncherState, Screen};
use crate::cli::LocalGameMode;
use crate::gles::ui::Ui2dRenderer;

pub(super) fn home_button_rect(viewport: [i32; 2], idx: usize) -> [f32; 4] {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    let bw = 440.0;
    let bh = 56.0;
    let gap = 16.0;
    let y0 = (h * 0.48).max(260.0);
    [(w - bw) * 0.5, y0 + idx as f32 * (bh + gap), bw, bh]
}

pub(super) fn worlds_panel_rect(viewport: [i32; 2]) -> [f32; 4] {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    let pw = 760.0_f32.min(w - 48.0);
    let ph = 520.0_f32.min(h - 90.0);
    [(w - pw) * 0.5, (h - ph) * 0.5 - 12.0, pw, ph]
}

pub(super) fn worlds_page_rects(viewport: [i32; 2]) -> ([f32; 4], [f32; 4]) {
    let p = worlds_panel_rect(viewport);
    let y = p[1] + 48.0;
    (
        [p[0] + 24.0, y, 112.0, 28.0],
        [p[0] + p[2] - 136.0, y, 112.0, 28.0],
    )
}

pub(super) fn world_row_rect(viewport: [i32; 2], row: usize) -> [f32; 4] {
    let p = worlds_panel_rect(viewport);
    let rw = p[2] - 48.0;
    let rh = 52.0;
    let gap = 10.0;
    let y0 = p[1] + 92.0;
    [p[0] + 24.0, y0 + row as f32 * (rh + gap), rw, rh]
}

pub(super) fn world_row_delete_rect(viewport: [i32; 2], row: usize) -> [f32; 4] {
    let r = world_row_rect(viewport, row);
    [r[0] + r[2] - 44.0, r[1] + 8.0, 36.0, 36.0]
}

pub(super) fn worlds_action_rect(viewport: [i32; 2], btn: usize) -> [f32; 4] {
    let p = worlds_panel_rect(viewport);
    let gap = 12.0;
    let bw = (p[2] - 48.0 - gap * 3.0) * 0.25;
    let bh = 46.0;
    let y = p[1] + p[3] - bh - 20.0;
    [p[0] + 24.0 + btn as f32 * (bw + gap), y, bw, bh]
}

pub(super) fn confirm_button_rect(viewport: [i32; 2], idx: usize) -> [f32; 4] {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    let bw = 190.0;
    let bh = 46.0;
    let gap = 24.0;
    let x0 = w * 0.5 - bw - gap * 0.5;
    [x0 + idx as f32 * (bw + gap), h * 0.5 + 34.0, bw, bh]
}

pub(super) fn point_in_rect(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

pub(super) fn draw_launcher(
    state: &LauncherState,
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    viewport: [i32; 2],
    mouse_pos: [f32; 2],
    show_cursor: bool,
) {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;

    match state.screen {
        Screen::Home => draw_home(state, gl, ui, viewport, mouse_pos, show_cursor),
        Screen::Worlds | Screen::ConfirmDelete { .. } => {
            draw_worlds(state, gl, ui, viewport, mouse_pos, show_cursor);
            if let Screen::ConfirmDelete { world_index } = state.screen {
                draw_confirm(state, gl, ui, viewport, mouse_pos, show_cursor, world_index);
            }
        }
    }

    if let Some(notice) = &state.status_notice {
        let upper = notice.to_ascii_uppercase();
        let max_chars = ((w - 64.0) / (6.0 * 1.6)).floor().max(24.0) as usize;
        let shown: String = if upper.chars().count() > max_chars {
            let mut clipped: String = upper.chars().take(max_chars.saturating_sub(3)).collect();
            clipped.push_str("...");
            clipped
        } else {
            upper
        };
        let nw = (ui.measure_text(&shown, 1.6) + 28.0).min(w - 24.0);
        ui.rect(
            gl,
            [(w - nw) * 0.5, h - 78.0, nw, 28.0],
            [0.55, 0.14, 0.14, 0.94],
        );
        ui.text_centered(gl, &shown, w * 0.5, h - 70.0, 1.6, [1.0, 0.95, 0.95, 1.0]);
    }

    let footer = "MOUSE: CLICK   ARROWS / D-PAD: MOVE   ENTER / A: SELECT   ESC / B: BACK";
    ui.rect(gl, [0.0, h - 34.0, w, 34.0], [0.03, 0.04, 0.07, 0.62]);
    ui.text_centered(gl, footer, w * 0.5, h - 24.0, 1.6, [0.88, 0.91, 0.96, 0.9]);

    if show_cursor {
        ui.cursor(gl, mouse_pos);
    }
}

fn draw_home(
    state: &LauncherState,
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    viewport: [i32; 2],
    mouse_pos: [f32; 2],
    show_cursor: bool,
) {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    ui.rect(gl, [0.0, 0.0, w, h], [0.03, 0.05, 0.09, 0.28]);

    let icon_size = 56.0;
    let ix = (w - icon_size) * 0.5;
    let iy = (h * 0.14).max(36.0);
    ui.rect(gl, [ix, iy, icon_size, icon_size], [0.48, 0.33, 0.20, 1.0]);
    ui.rect(gl, [ix, iy, icon_size, 18.0], [0.32, 0.68, 0.24, 1.0]);
    ui.rect(
        gl,
        [ix + 8.0, iy + 18.0, 12.0, 8.0],
        [0.32, 0.68, 0.24, 1.0],
    );
    ui.rect(
        gl,
        [ix + 34.0, iy + 18.0, 14.0, 10.0],
        [0.32, 0.68, 0.24, 1.0],
    );
    ui.rect_outline(
        gl,
        [ix, iy, icon_size, icon_size],
        3.0,
        [0.10, 0.12, 0.10, 0.95],
    );

    ui.text_centered(
        gl,
        "CINNABAR",
        w * 0.5,
        iy + icon_size + 18.0,
        6.0,
        [1.0, 1.0, 1.0, 1.0],
    );
    ui.text_centered(
        gl,
        "MINECRAFT FOR THEA1200",
        w * 0.5,
        iy + icon_size + 66.0,
        2.0,
        [0.98, 0.94, 0.58, 1.0],
    );

    let play_label = match state.worlds.first() {
        Some(entry) => {
            let mode = match entry.mode {
                LocalGameMode::Creative => "CREATIVE",
                LocalGameMode::Survival => "SURVIVAL",
            };
            format!("PLAY: {} ({mode})", entry.name.to_ascii_uppercase())
        }
        None => String::from("PLAY NEW WORLD"),
    };
    let worlds_label = if state.worlds.is_empty() {
        String::from("CHOOSE OR CREATE WORLD")
    } else {
        format!("WORLDS ({})", state.worlds.len())
    };
    let buttons: [(&str, bool); 3] = [(&play_label, true), (&worlds_label, false), ("QUIT", false)];
    for (idx, (label, primary)) in buttons.iter().enumerate() {
        let rect = home_button_rect(viewport, idx);
        let hovered = show_cursor && point_in_rect(mouse_pos[0], mouse_pos[1], rect);
        let focused = idx == state.home_focus || hovered;
        let bg = if focused {
            [0.24, 0.56, 0.24, 0.96]
        } else if *primary {
            [0.18, 0.42, 0.18, 0.94]
        } else {
            [0.18, 0.20, 0.25, 0.92]
        };
        let border = if focused {
            [0.94, 0.98, 0.88, 1.0]
        } else {
            [0.44, 0.47, 0.54, 0.92]
        };
        ui.rect(gl, rect, bg);
        ui.rect_outline(gl, rect, if focused { 3.0 } else { 2.0 }, border);
        ui.text_centered(
            gl,
            label,
            rect[0] + rect[2] * 0.5,
            rect[1] + (rect[3] - 16.0) * 0.5,
            2.2,
            [1.0, 1.0, 1.0, 1.0],
        );
    }
}

fn draw_worlds(
    state: &LauncherState,
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    viewport: [i32; 2],
    mouse_pos: [f32; 2],
    show_cursor: bool,
) {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    ui.rect(gl, [0.0, 0.0, w, h], [0.04, 0.06, 0.10, 0.58]);
    let panel = worlds_panel_rect(viewport);
    ui.rect(gl, panel, [0.11, 0.12, 0.15, 0.95]);
    ui.rect_outline(gl, panel, 3.0, [0.48, 0.50, 0.56, 0.95]);
    ui.text_centered(
        gl,
        "SELECT WORLD",
        w * 0.5,
        panel[1] + 18.0,
        3.0,
        [1.0, 1.0, 1.0, 1.0],
    );

    let page_count = state.worlds_page_count();
    if page_count > 1 {
        let (prev_r, next_r) = worlds_page_rects(viewport);
        let p_txt = format!("PAGE {} / {}", state.worlds_page + 1, page_count);
        ui.text_centered(
            gl,
            &p_txt,
            w * 0.5,
            panel[1] + 54.0,
            2.0,
            [0.85, 0.88, 0.94, 0.95],
        );
        for (r, text) in [(prev_r, "< PREV"), (next_r, "NEXT >")] {
            let hov = show_cursor && point_in_rect(mouse_pos[0], mouse_pos[1], r);
            ui.rect(
                gl,
                r,
                if hov {
                    [0.24, 0.50, 0.24, 0.95]
                } else {
                    [0.20, 0.22, 0.27, 0.94]
                },
            );
            ui.rect_outline(gl, r, 2.0, [0.5, 0.53, 0.6, 0.95]);
            ui.text_centered(
                gl,
                text,
                r[0] + r[2] * 0.5,
                r[1] + 7.0,
                2.0,
                [1.0, 1.0, 1.0, 1.0],
            );
        }
    }

    let (start, len) = state.page_slice();
    if len == 0 {
        ui.text_centered(
            gl,
            "NO SAVED WORLDS YET",
            w * 0.5,
            panel[1] + 190.0,
            2.5,
            [0.82, 0.85, 0.90, 0.95],
        );
        ui.text_centered(
            gl,
            "CLICK + NEW CREATIVE OR + NEW SURVIVAL BELOW",
            w * 0.5,
            panel[1] + 228.0,
            1.8,
            [0.72, 0.76, 0.82, 0.9],
        );
    } else {
        for row in 0..len {
            let idx = start + row;
            let entry = &state.worlds[idx];
            let rect = world_row_rect(viewport, row);
            let del_r = world_row_delete_rect(viewport, row);
            let del_hov = show_cursor && point_in_rect(mouse_pos[0], mouse_pos[1], del_r);
            let hovered =
                show_cursor && !del_hov && point_in_rect(mouse_pos[0], mouse_pos[1], rect);
            let focused = state.screen == Screen::Worlds && (row == state.worlds_focus || hovered);
            let selected = idx == state.selected_world;
            ui.rect(
                gl,
                rect,
                if focused {
                    [0.22, 0.46, 0.24, 0.96]
                } else if selected {
                    [0.20, 0.24, 0.30, 0.95]
                } else {
                    [0.18, 0.20, 0.24, 0.94]
                },
            );
            ui.rect_outline(
                gl,
                rect,
                if focused { 3.0 } else { 2.0 },
                if focused {
                    [0.92, 0.98, 0.88, 1.0]
                } else if selected {
                    [0.64, 0.74, 0.86, 0.95]
                } else {
                    [0.38, 0.40, 0.46, 0.9]
                },
            );
            ui.text(
                gl,
                &entry.name.to_ascii_uppercase(),
                rect[0] + 18.0,
                rect[1] + 17.0,
                2.2,
                [1.0, 1.0, 1.0, 1.0],
            );
            let (badge, badge_col) = match entry.mode {
                LocalGameMode::Creative => ("CREATIVE", [0.24, 0.60, 0.28, 0.95]),
                LocalGameMode::Survival => ("SURVIVAL", [0.76, 0.44, 0.16, 0.95]),
            };
            let badge_rect = [rect[0] + rect[2] - 176.0, rect[1] + 11.0, 118.0, 30.0];
            ui.rect(gl, badge_rect, badge_col);
            ui.text_centered(
                gl,
                badge,
                badge_rect[0] + badge_rect[2] * 0.5,
                badge_rect[1] + 8.0,
                1.8,
                [1.0, 1.0, 1.0, 1.0],
            );
            ui.rect(
                gl,
                del_r,
                if del_hov {
                    [0.74, 0.20, 0.20, 0.98]
                } else {
                    [0.32, 0.16, 0.18, 0.9]
                },
            );
            ui.rect_outline(gl, del_r, 1.5, [0.7, 0.4, 0.4, 0.9]);
            ui.text_centered(
                gl,
                "X",
                del_r[0] + del_r[2] * 0.5,
                del_r[1] + 10.0,
                2.0,
                [1.0, 0.92, 0.92, 1.0],
            );
        }
    }

    let actions = ["+ NEW CREATIVE", "+ NEW SURVIVAL", "DELETE", "BACK"];
    for (btn, label) in actions.iter().enumerate() {
        let rect = worlds_action_rect(viewport, btn);
        let disabled = btn == 2 && state.worlds.is_empty();
        let hovered = show_cursor && !disabled && point_in_rect(mouse_pos[0], mouse_pos[1], rect);
        let focused =
            state.screen == Screen::Worlds && (len + btn == state.worlds_focus || hovered);
        let bg = if disabled {
            [0.14, 0.15, 0.17, 0.7]
        } else if focused && btn == 2 {
            [0.64, 0.20, 0.20, 0.96]
        } else if focused {
            [0.24, 0.54, 0.24, 0.96]
        } else {
            [0.22, 0.24, 0.29, 0.94]
        };
        ui.rect(gl, rect, bg);
        ui.rect_outline(
            gl,
            rect,
            if focused { 3.0 } else { 2.0 },
            if focused {
                [0.95, 0.98, 0.9, 1.0]
            } else {
                [0.42, 0.44, 0.50, 0.9]
            },
        );
        ui.text_centered(
            gl,
            label,
            rect[0] + rect[2] * 0.5,
            rect[1] + 15.0,
            1.8,
            if disabled {
                [0.5, 0.52, 0.56, 0.7]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            },
        );
    }
}

fn draw_confirm(
    state: &LauncherState,
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    viewport: [i32; 2],
    mouse_pos: [f32; 2],
    show_cursor: bool,
    world_index: usize,
) {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    ui.rect(gl, [0.0, 0.0, w, h], [0.0, 0.0, 0.0, 0.58]);
    let box_r = [w * 0.5 - 240.0, h * 0.5 - 105.0, 480.0, 210.0];
    ui.rect(gl, box_r, [0.14, 0.11, 0.12, 0.98]);
    ui.rect_outline(gl, box_r, 3.0, [0.85, 0.36, 0.34, 1.0]);
    let name = state
        .worlds
        .get(world_index)
        .map(|e| e.name.to_ascii_uppercase())
        .unwrap_or_default();
    ui.text_centered(
        gl,
        &format!("DELETE \"{name}\"?"),
        w * 0.5,
        box_r[1] + 32.0,
        2.5,
        [1.0, 0.94, 0.94, 1.0],
    );
    ui.text_centered(
        gl,
        "THIS CANNOT BE UNDONE",
        w * 0.5,
        box_r[1] + 74.0,
        2.0,
        [0.95, 0.72, 0.72, 1.0],
    );
    for (idx, label) in [(0usize, "CANCEL"), (1usize, "YES, DELETE")] {
        let r = confirm_button_rect(viewport, idx);
        let hov = show_cursor && point_in_rect(mouse_pos[0], mouse_pos[1], r);
        let foc = idx == state.confirm_focus || hov;
        let bg = if idx == 1 && foc {
            [0.74, 0.20, 0.20, 0.98]
        } else if foc {
            [0.24, 0.52, 0.26, 0.98]
        } else {
            [0.22, 0.24, 0.28, 0.95]
        };
        ui.rect(gl, r, bg);
        ui.rect_outline(gl, r, if foc { 3.0 } else { 2.0 }, [0.92, 0.94, 0.96, 1.0]);
        ui.text_centered(
            gl,
            label,
            r[0] + r[2] * 0.5,
            r[1] + 15.0,
            2.0,
            [1.0, 1.0, 1.0, 1.0],
        );
    }
}
