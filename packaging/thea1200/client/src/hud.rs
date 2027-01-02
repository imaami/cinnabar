//! In-game HUD rendering: crosshair, 9-slot hotbar, survival bars, chat feed and F3 debug overlay.

use crate::gles::ui::Ui2dRenderer;
use crate::session::items::PlayerItems;
use assets::{HudTextureRole, RuntimeHudCatalog, RuntimeIconCatalog};
use glam::Vec3;
use glow::HasContext as _;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Optional compiled HUD/icon carriers uploaded on demand to GLES 3.0.
pub struct HudAssets {
    sprites: HashMap<HudTextureRole, glow::Texture>,
    pub pictures: Option<Arc<RuntimeHudCatalog>>,
    pub icons: Option<Arc<RuntimeIconCatalog>>,
}

impl HudAssets {
    /// Loads `vanilla-v1.mcbehud` and `vanilla-v1.mcbeico` from `assets_dir` when present.
    pub fn load(gl: &glow::Context, ui: &Ui2dRenderer, assets_dir: Option<&Path>) -> Self {
        let mut sprites = HashMap::new();
        let mut pictures = None;
        let mut icons = None;
        if let Some(dir) = assets_dir {
            let hud_path = dir.join(assets::carriers::HUD.output);
            if let Ok(bytes) = std::fs::read(&hud_path)
                && let Ok(catalog) = RuntimeHudCatalog::decode(&bytes)
            {
                let wanted = [
                    HudTextureRole::Crosshair,
                    HudTextureRole::Hotbar0,
                    HudTextureRole::Hotbar1,
                    HudTextureRole::Hotbar2,
                    HudTextureRole::Hotbar3,
                    HudTextureRole::Hotbar4,
                    HudTextureRole::Hotbar5,
                    HudTextureRole::Hotbar6,
                    HudTextureRole::Hotbar7,
                    HudTextureRole::Hotbar8,
                    HudTextureRole::SelectedHotbarSlot,
                    HudTextureRole::HeartBackground,
                    HudTextureRole::HeartFull,
                    HudTextureRole::HeartHalf,
                    HudTextureRole::HungerBackground,
                    HudTextureRole::HungerFull,
                    HudTextureRole::HungerHalf,
                    HudTextureRole::ArmorEmpty,
                    HudTextureRole::ArmorFull,
                    HudTextureRole::ArmorHalf,
                    HudTextureRole::BubbleFull,
                    HudTextureRole::BubbleEmpty,
                    HudTextureRole::ExperienceBarBackground182,
                    HudTextureRole::ExperienceBarProgress182,
                ];
                for role in wanted {
                    let tex = catalog.texture(role);
                    if let Ok(handle) =
                        ui.upload_rgba_texture(gl, tex.width, tex.height, &tex.rgba8)
                    {
                        sprites.insert(role, handle);
                    }
                }
                pictures = Some(Arc::new(catalog));
            }
            let icon_path = dir.join(assets::carriers::ICON.output);
            if let Ok(bytes) = std::fs::read(&icon_path)
                && let Ok(catalog) = RuntimeIconCatalog::decode(&bytes)
            {
                icons = Some(Arc::new(catalog));
            }
        }
        Self {
            sprites,
            pictures,
            icons,
        }
    }

    pub fn sprite(&self, role: HudTextureRole) -> Option<glow::Texture> {
        self.sprites.get(&role).copied()
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: deletes owned HUD sprite textures once at shutdown.
        unsafe {
            for (_, tex) in self.sprites.drain() {
                gl.delete_texture(tex);
            }
        }
    }
}

/// Optional F3 debug stats shown in the top-left corner when toggled.
pub struct DebugOverlayInfo<'a> {
    pub fps: f32,
    pub position: Vec3,
    pub chunks: usize,
    pub vbo_kib: usize,
    pub mode_label: &'a str,
    pub time_ticks: i64,
    pub target_block: Option<[i32; 3]>,
}

/// Draws the entire in-game HUD (crosshair, hotbar, survival vitals, chat, optional debug stats).
#[allow(clippy::too_many_arguments)]
pub fn draw_hud(
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    hud: &HudAssets,
    items: &PlayerItems,
    viewport: [i32; 2],
    menu_open: bool,
    underwater: bool,
    debug: Option<&DebugOverlayInfo<'_>>,
) {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    let gui_scale = ((h / 240.0).floor()).clamp(2.0, 4.0);

    // 1. Crosshair (inverted blend, hidden when a menu overlay is active).
    if !menu_open {
        let cx = (w * 0.5).round();
        let cy = (h * 0.5).round();
        if let Some(tex) = hud.sprite(HudTextureRole::Crosshair) {
            let side = 15.0 * (gui_scale * 0.67).max(1.5).round();
            ui.sprite(
                gl,
                tex,
                [cx - side * 0.5, cy - side * 0.5, side, side],
                [0.0, 0.0, 1.0, 1.0],
                [1.0, 1.0, 1.0, 0.9],
                true,
            );
        } else {
            let arm = 7.0 * (gui_scale * 0.5);
            let thick = 2.0;
            let half = thick * 0.5;
            // Split the vertical bar around the center so inverted blending never cancels out the intersection.
            ui.rect_inverted(gl, [cx - arm, cy - half, arm * 2.0, thick], [1.0; 4]);
            ui.rect_inverted(gl, [cx - half, cy - arm, thick, arm - half], [1.0; 4]);
            ui.rect_inverted(gl, [cx - half, cy + half, thick, arm - half], [1.0; 4]);
        }
    }

    // 2. Nine-slot hotbar centered at the bottom.
    let slot_px = 20.0 * gui_scale;
    let bar_w = slot_px * 9.0;
    let bar_h = 22.0 * gui_scale;
    let bar_x = ((w - bar_w) * 0.5).round();
    let bar_y = (h - bar_h - 6.0 * gui_scale).round();
    let selected = usize::from(items.selected_slot());
    let slots = items.hotbar_views();

    let hotbar_roles = [
        HudTextureRole::Hotbar0,
        HudTextureRole::Hotbar1,
        HudTextureRole::Hotbar2,
        HudTextureRole::Hotbar3,
        HudTextureRole::Hotbar4,
        HudTextureRole::Hotbar5,
        HudTextureRole::Hotbar6,
        HudTextureRole::Hotbar7,
        HudTextureRole::Hotbar8,
    ];

    if hud.sprite(HudTextureRole::Hotbar0).is_none() {
        ui.rect(
            gl,
            [bar_x - 2.0, bar_y - 2.0, bar_w + 4.0, bar_h + 4.0],
            [0.06, 0.06, 0.07, 0.78],
        );
    }
    for (idx, slot) in slots.iter().enumerate() {
        let sx = bar_x + idx as f32 * slot_px;
        if let Some(tex) = hud.sprite(hotbar_roles[idx]) {
            ui.sprite(
                gl,
                tex,
                [sx, bar_y, slot_px, bar_h],
                [0.0, 0.0, 1.0, 1.0],
                [1.0; 4],
                false,
            );
        } else {
            ui.rect(
                gl,
                [sx + 2.0, bar_y + 2.0, slot_px - 4.0, bar_h - 4.0],
                [0.16, 0.16, 0.18, 0.82],
            );
            ui.rect_outline(
                gl,
                [sx + 2.0, bar_y + 2.0, slot_px - 4.0, bar_h - 4.0],
                2.0,
                [0.32, 0.32, 0.36, 0.9],
            );
        }
        if let Some(item) = slot {
            let pad = 3.0 * gui_scale;
            let icon_rect = [
                sx + pad,
                bar_y + pad,
                slot_px - pad * 2.0,
                bar_h - pad * 2.0,
            ];
            if !ui.draw_item_icon(
                gl,
                hud.icons.as_deref(),
                &item.identifier,
                item.metadata,
                icon_rect,
            ) {
                let col = item_accent_color(&item.identifier);
                ui.rect(gl, icon_rect, col);
                ui.rect_outline(gl, icon_rect, 2.0, [0.08, 0.08, 0.08, 0.85]);
            }
            if item.count > 1 {
                let label = item.count.to_string();
                let text_scale = (gui_scale * 0.65).max(1.5).round();
                let tw = ui.measure_text(&label, text_scale);
                ui.text(
                    gl,
                    &label,
                    sx + slot_px - tw - 2.0 * gui_scale,
                    bar_y + bar_h - 9.0 * text_scale,
                    text_scale,
                    [1.0, 1.0, 1.0, 1.0],
                );
            }
        }
    }
    // Selected slot highlight frame.
    let sel_x = bar_x + selected as f32 * slot_px - gui_scale;
    let sel_y = bar_y - gui_scale;
    if let Some(tex) = hud.sprite(HudTextureRole::SelectedHotbarSlot) {
        ui.sprite(
            gl,
            tex,
            [
                sel_x,
                sel_y,
                slot_px + 2.0 * gui_scale,
                bar_h + 2.0 * gui_scale,
            ],
            [0.0, 0.0, 1.0, 1.0],
            [1.0; 4],
            false,
        );
    } else {
        ui.rect_outline(
            gl,
            [
                sel_x,
                sel_y,
                slot_px + 2.0 * gui_scale,
                bar_h + 2.0 * gui_scale,
            ],
            3.0,
            [1.0, 1.0, 1.0, 0.98],
        );
    }

    // 3. Survival status bars (XP, Health hearts, Armor, Hunger drumsticks, Oxygen bubbles).
    let mut above_bar_y = bar_y - 10.0 * gui_scale;
    if !items.is_creative() {
        let vitals = items.ui.hud();
        let (xp_level, xp_progress) = vitals
            .experience()
            .map_or((0, 0.0), |xp| (xp.level, xp.progress));
        let xp_h = 5.0 * gui_scale;
        let xp_y = bar_y - xp_h - 3.0 * gui_scale;
        if let Some(bg) = hud.sprite(HudTextureRole::ExperienceBarBackground182) {
            ui.sprite(
                gl,
                bg,
                [bar_x, xp_y, bar_w, xp_h],
                [0.0, 0.0, 1.0, 1.0],
                [1.0; 4],
                false,
            );
            if let Some(fill) = hud.sprite(HudTextureRole::ExperienceBarProgress182)
                && xp_progress > 0.005
            {
                let frac = xp_progress.clamp(0.0, 1.0);
                ui.sprite(
                    gl,
                    fill,
                    [bar_x, xp_y, bar_w * frac, xp_h],
                    [0.0, 0.0, frac, 1.0],
                    [1.0; 4],
                    false,
                );
            }
        } else {
            ui.rect(gl, [bar_x, xp_y, bar_w, xp_h], [0.08, 0.12, 0.08, 0.85]);
            ui.rect(
                gl,
                [bar_x, xp_y, bar_w * xp_progress.clamp(0.0, 1.0), xp_h],
                [0.46, 0.92, 0.24, 0.95],
            );
        }
        if xp_level > 0 {
            let lvl = xp_level.to_string();
            ui.text_centered(
                gl,
                &lvl,
                w * 0.5,
                xp_y - 6.0 * gui_scale,
                gui_scale * 0.8,
                [0.55, 1.0, 0.25, 1.0],
            );
        }

        let icon_s = 9.0 * gui_scale;
        let step = 8.0 * gui_scale;
        let vitals_y = xp_y - icon_s - 3.0 * gui_scale;
        above_bar_y = vitals_y - 8.0 * gui_scale;

        // 10 hearts on the left.
        let health_half = points(vitals.health());
        for i in 0..10i32 {
            let hx = bar_x + i as f32 * step;
            draw_vital_icon(
                gl,
                ui,
                hud,
                [hx, vitals_y, icon_s, icon_s],
                health_half - i * 2,
                (
                    HudTextureRole::HeartBackground,
                    HudTextureRole::HeartFull,
                    HudTextureRole::HeartHalf,
                ),
                [0.86, 0.12, 0.14, 1.0],
            );
        }

        // Optional armor row above hearts.
        if items.armor > 0.5 {
            let armor_half = items.armor.round().clamp(0.0, 20.0) as i32;
            let armor_y = vitals_y - icon_s - 2.0 * gui_scale;
            above_bar_y = armor_y - 8.0 * gui_scale;
            for i in 0..10i32 {
                let ax = bar_x + i as f32 * step;
                draw_vital_icon(
                    gl,
                    ui,
                    hud,
                    [ax, armor_y, icon_s, icon_s],
                    armor_half - i * 2,
                    (
                        HudTextureRole::ArmorEmpty,
                        HudTextureRole::ArmorFull,
                        HudTextureRole::ArmorHalf,
                    ),
                    [0.78, 0.82, 0.88, 1.0],
                );
            }
        }

        // 10 hunger drumsticks on the right (right-to-left like vanilla).
        let hunger_half = points(vitals.hunger());
        for i in 0..10i32 {
            let fx = bar_x + bar_w - icon_s - i as f32 * step;
            draw_vital_icon(
                gl,
                ui,
                hud,
                [fx, vitals_y, icon_s, icon_s],
                hunger_half - i * 2,
                (
                    HudTextureRole::HungerBackground,
                    HudTextureRole::HungerFull,
                    HudTextureRole::HungerHalf,
                ),
                [0.78, 0.48, 0.22, 1.0],
            );
        }

        // Oxygen bubbles above hunger when underwater.
        let air = vitals.air().map_or(1.0, |air| {
            f32::from(air.current()) / f32::from(air.maximum())
        });
        if underwater || air < 1.0 {
            let bubbles = (air * 10.0).ceil() as i32;
            let bubble_y = vitals_y - icon_s - 2.0 * gui_scale;
            for i in 0..bubbles.clamp(0, 10) {
                let bx = bar_x + bar_w - icon_s - i as f32 * step;
                if let Some(tex) = hud.sprite(HudTextureRole::BubbleFull) {
                    ui.sprite(
                        gl,
                        tex,
                        [bx, bubble_y, icon_s, icon_s],
                        [0.0, 0.0, 1.0, 1.0],
                        [1.0; 4],
                        false,
                    );
                } else {
                    ui.rect(
                        gl,
                        [bx + 2.0, bubble_y + 2.0, icon_s - 4.0, icon_s - 4.0],
                        [0.35, 0.78, 1.0, 0.9],
                    );
                }
            }
        }
    }

    // 4. Action-bar or selected-item banner above the hotbar.
    let banner = items
        .action_bar
        .as_ref()
        .map(|(t, _)| t.as_str())
        .or_else(|| items.selected_label.as_ref().map(|(t, _)| t.as_str()));
    if let Some(text) = banner {
        ui.text_centered(
            gl,
            text,
            w * 0.5,
            above_bar_y - 4.0 * gui_scale,
            2.0,
            [1.0, 1.0, 0.92, 0.95],
        );
    }

    // 5. Recent chat lines in bottom-left.
    let mut chat_y = h - bar_h - 48.0 * gui_scale;
    for (line, _) in items.chat_lines.iter().rev() {
        let tw = ui.measure_text(line, 2.0);
        ui.rect(
            gl,
            [14.0, chat_y - 3.0, tw + 12.0, 20.0],
            [0.0, 0.0, 0.0, 0.45],
        );
        ui.text(gl, line, 20.0, chat_y, 2.0, [0.96, 0.96, 0.96, 0.95]);
        chat_y -= 22.0;
    }

    // 6. Controls hint (top-right, subtle) and optional F3 debug bar (top-left).
    if !menu_open {
        let hint = "E: INVENTORY  ESC: MENU  F3: INFO";
        let hw = ui.measure_text(hint, 1.5);
        ui.rect(
            gl,
            [w - hw - 20.0, 10.0, hw + 12.0, 18.0],
            [0.0, 0.0, 0.0, 0.35],
        );
        ui.text(gl, hint, w - hw - 14.0, 14.0, 1.5, [0.92, 0.94, 0.98, 0.85]);
    }

    if let Some(info) = debug {
        let lines = [
            format!(
                "CINNABAR THEA1200 | {:.0} FPS | {}",
                info.fps, info.mode_label
            ),
            format!(
                "XYZ: {:.1} / {:.1} / {:.1} | TIME: {}",
                info.position.x,
                info.position.y,
                info.position.z,
                info.time_ticks.rem_euclid(i64::from(world::TICKS_PER_DAY))
            ),
            format!(
                "SUB-CHUNKS: {} ({} KiB VBO) | TARGET: {}",
                info.chunks,
                info.vbo_kib,
                info.target_block
                    .map(|p| format!("{}, {}, {}", p[0], p[1], p[2]))
                    .unwrap_or_else(|| "NONE".into())
            ),
        ];
        for (i, line) in lines.iter().enumerate() {
            let y = 12.0 + i as f32 * 20.0;
            let lw = ui.measure_text(line, 2.0);
            ui.rect(gl, [10.0, y - 2.0, lw + 10.0, 18.0], [0.0, 0.0, 0.0, 0.50]);
            ui.text(gl, line, 15.0, y, 2.0, [0.95, 0.98, 0.95, 0.98]);
        }
    }
}

/// Draws a friendly centered loading screen while joining and receiving initial chunks.
pub fn draw_loading_screen(
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    viewport: [i32; 2],
    headline: &str,
    detail: &str,
) {
    let w = viewport[0].max(1) as f32;
    let h = viewport[1].max(1) as f32;
    ui.rect(gl, [0.0, 0.0, w, h], [0.10, 0.14, 0.18, 1.0]);
    let panel = [w * 0.5 - 260.0, h * 0.5 - 64.0, 520.0, 128.0];
    ui.rect(gl, panel, [0.06, 0.08, 0.11, 0.92]);
    ui.rect_outline(gl, panel, 3.0, [0.38, 0.68, 0.34, 0.95]);
    ui.text_centered(
        gl,
        headline,
        w * 0.5,
        h * 0.5 - 32.0,
        3.0,
        [1.0, 1.0, 1.0, 1.0],
    );
    ui.text_centered(
        gl,
        detail,
        w * 0.5,
        h * 0.5 + 14.0,
        2.0,
        [0.78, 0.86, 0.80, 0.95],
    );
}

/// Tells the player that the screen they opened still loads.
pub fn draw_wait(gl: &glow::Context, ui: &mut Ui2dRenderer, [width, height]: [i32; 2]) {
    let [x, y] = [width as f32 * 0.5, height as f32 * 0.5];
    ui.text_centered(gl, "ONE MOMENT...", x, y - 40.0, 3.0, [1.0; 4]);
}

/// A vital in half icons of a ten-icon row, full until the server first sends it.
fn points(stat: Option<ui::BoundedStat>) -> i32 {
    stat.map_or(20, |stat| {
        let points = f32::from(stat.current()) / f32::from(stat.scale());
        points.round().clamp(0.0, 20.0) as i32
    })
}

fn draw_vital_icon(
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    hud: &HudAssets,
    rect: [f32; 4],
    remaining_half: i32,
    roles: (HudTextureRole, HudTextureRole, HudTextureRole),
    fallback_rgb: [f32; 4],
) {
    let (bg_role, full_role, half_role) = roles;
    if let Some(bg) = hud.sprite(bg_role) {
        ui.sprite(gl, bg, rect, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false);
        if remaining_half >= 2 {
            if let Some(full) = hud.sprite(full_role) {
                ui.sprite(gl, full, rect, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false);
            }
        } else if remaining_half == 1
            && let Some(half) = hud.sprite(half_role)
        {
            ui.sprite(gl, half, rect, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false);
        }
    } else {
        ui.rect(gl, rect, [0.08, 0.08, 0.10, 0.75]);
        if remaining_half >= 2 {
            ui.rect(
                gl,
                [rect[0] + 2.0, rect[1] + 2.0, rect[2] - 4.0, rect[3] - 4.0],
                fallback_rgb,
            );
        } else if remaining_half == 1 {
            ui.rect(
                gl,
                [
                    rect[0] + 2.0,
                    rect[1] + 2.0,
                    (rect[2] - 4.0) * 0.5,
                    rect[3] - 4.0,
                ],
                fallback_rgb,
            );
        }
    }
}

/// Deterministic recognizable fallback color for items/blocks without an icon texture.
pub fn item_accent_color(id: &str) -> [f32; 4] {
    let mut hash: u32 = 2_166_136_261;
    for byte in id.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    let hue = (hash % 360) as f32;
    let sat = 0.45 + ((hash >> 9) & 0x3f) as f32 / 63.0 * 0.35;
    let val = 0.58 + ((hash >> 15) & 0x3f) as f32 / 63.0 * 0.32;
    let c = val * sat;
    let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = val - c;
    let (r, g, b) = match (hue as u32) / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m, 1.0]
}
