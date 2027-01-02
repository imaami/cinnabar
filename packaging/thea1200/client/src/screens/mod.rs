//! Bedrock's own inventory, container, sign, bed and death screens, laid out by the shared UI crates.

mod bed;
mod pad;
mod pointer;
mod sign;
#[cfg(test)]
pub(crate) mod tests;
mod trim;

use crate::input::ScreenInput;
use anyhow::{Context, Result};
use assets::RuntimeEquipmentCatalog;
use assets::carriers::{self, startup};
use assets::{RuntimeFontCatalog, RuntimeHudCatalog, RuntimeIconCatalog, RuntimeLangCatalog};
use client_ui::ui_runtime::{
    UiRuntime,
    json_ui_assets::{LoadedUiAssets, require_ui_assets},
    presentation::{
        ItemIconFrames, PendingUiPublication, PreparedJsonUi, PreviewCapture,
        UiPresentationRuntime, capture_hud_frame, player_preview::PlayerPreviewPose,
        render_prepared_ui,
    },
};
use client_world::ui_read::InventoryUi;
use launcher::menu::settings_options::{SettingId, SettingsOptions};
use launcher::menu::{MenuAction, MenuView};
use player_state::PlayerState;
use render_model::{UiRebuildCause, UiRenderInput, UiTexturePage};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use ui::{TextLayoutCache, UiPoint};
use ui_engine::sources::{ImageWork, RemoteImage, RemoteSource};

/// How many measured lines of a sign stay known, and in how much memory.
const SIGN_LINES: usize = 16;
const SIGN_LINE_BYTES: usize = 256 * 1024;

/// Screens show no picture from the network.
struct NoDownloads;

impl RemoteSource for NoDownloads {
    fn state(&self, _: &str) -> RemoteImage {
        RemoteImage::Failed
    }
}

/// The names of items and the texts of the screens, if the bundle has them.
pub fn load_language(assets_dir: &Path) -> Option<Arc<RuntimeLangCatalog>> {
    let world = assets_dir.join(carriers::WORLD.output);
    match startup::require_lang_assets(&world, assets::VANILLA_SOURCE_MANIFEST) {
        Ok(loaded) => Some(loaded.into_runtime()),
        Err(error) => {
            eprintln!("item names fall back to English identifiers: {error}");
            None
        }
    }
}

/// The definitions and artwork of the screens the console shows.
fn load_definitions(world: &Path) -> Result<PreparedJsonUi> {
    let LoadedUiAssets { assets, item_glint } = require_ui_assets(world)?;
    let shown = trim::keep_screens(&assets, &trim::shown_screens())?;
    drop(assets);
    PreparedJsonUi::from_loaded(LoadedUiAssets {
        assets: Arc::new(shown),
        item_glint,
    })
    .map_err(anyhow::Error::msg)
    .context("read the screen files")
}

/// The devices over an open screen this frame.
pub struct Devices<'a> {
    pub input: &'a ScreenInput,
    /// The left and right stick, up positive.
    pub sticks: [[f32; 2]; 2],
    /// Where the mouse points in the window.
    pub mouse: [f32; 2],
    pub window: [i32; 2],
    pub now_millis: u64,
    /// How long the frame lasted.
    pub seconds: f32,
}

impl Devices<'_> {
    fn window_size(&self) -> [u32; 2] {
        self.window.map(|side| side.max(1).unsigned_abs())
    }
}

/// Lays out the open screen and applies the player's input to it.
pub struct Screens {
    presentation: UiPresentationRuntime,
    font: Arc<RuntimeFontCatalog>,
    /// What the player's figure wears under its armor.
    skin: Arc<[u8]>,
    /// The lines last measured against the board of a sign.
    sign_lines: TextLayoutCache,
}

impl Screens {
    /// Reads the font and screen files in `assets_dir`. `skin` is the player's, whose figure wears
    /// the pictures of `armor`.
    pub fn load(
        assets_dir: &Path,
        hud: Arc<RuntimeHudCatalog>,
        icons: Arc<RuntimeIconCatalog>,
        skin: Arc<[u8]>,
        armor: Option<Arc<RuntimeEquipmentCatalog>>,
    ) -> Result<Self> {
        let world = assets_dir.join(carriers::WORLD.output);
        let font = trim::keep_alphabets(&startup::load_font_assets(&world)?.into_runtime());
        let definitions = load_definitions(&world)?;
        let origin = Instant::now();
        let work = ImageWork {
            clock: Some(Arc::new(move || origin.elapsed())),
            workers: true,
        };
        let mut screens = Self::new(font.into(), definitions, hud, icons, skin, work)?;
        screens.presentation.set_equipment_catalog(armor);
        Ok(screens)
    }

    fn new(
        font: Arc<RuntimeFontCatalog>,
        definitions: PreparedJsonUi,
        hud: Arc<RuntimeHudCatalog>,
        icons: Arc<RuntimeIconCatalog>,
        skin: Arc<[u8]>,
        work: ImageWork,
    ) -> Result<Self> {
        let mut presentation =
            UiPresentationRuntime::with_hud_and_icons(Arc::clone(&font), hud, icons)
                .context("prepare the screens' pictures")?;
        presentation
            .enable_prepared_json_ui_with_sources(definitions, Arc::new(NoDownloads), work)
            .map_err(anyhow::Error::msg)
            .context("prepare the screens")?;
        // Sliding in would lay a screen out anew for every frame of the slide.
        let mut settings = SettingsOptions::default();
        settings.set(SettingId::ScreenAnimations.index(), 0);
        presentation.set_chat_settings_snapshot((Arc::new(settings), None));
        Ok(Self {
            presentation,
            font,
            skin,
            sign_lines: TextLayoutCache::new(SIGN_LINES, SIGN_LINE_BYTES),
        })
    }

    /// The letters of the screens, which signs use too.
    pub fn font(&self) -> &Arc<RuntimeFontCatalog> {
        &self.font
    }

    /// The shimmer over enchanted items.
    pub fn glint(&self) -> Option<&UiTexturePage> {
        self.presentation.item_glint_texture().map(Arc::as_ref)
    }

    /// Lays `menu` out in place of the HUD from the next frame on, or none.
    pub fn show_menu(&mut self, menu: Option<MenuView>) {
        self.presentation.hud_frame_mut().death_screen = menu.is_some();
        self.presentation.set_menu_view(menu);
    }

    /// The button of the last drawn menu at a point of the window.
    pub fn menu_button_at(&self, [x, y]: [f32; 2]) -> Option<MenuAction> {
        self.presentation.hit_test_menu(UiPoint::new(x, y).ok()?)
    }

    /// Applies what the devices did to the open screen, as it was last drawn.
    pub fn drive(&mut self, player: &mut PlayerState, ui: &mut UiRuntime, devices: &Devices<'_>) {
        if ui.local_sleeping() {
            self.lie_in_bed(ui, devices);
        } else if ui.sign_editor().is_open() {
            self.write_sign(ui, devices);
        } else {
            self.drive_container(player, ui, devices);
        }
    }

    /// Lays out the open screen for a window of `size`.
    pub fn frame(
        &mut self,
        player: &PlayerState,
        ui: &mut UiRuntime,
        world: Option<InventoryUi<'_>>,
        now_millis: u64,
        size: [i32; 2],
    ) -> Result<UiRenderInput> {
        self.presentation.publish_scene_inputs(ui);
        capture_hud_frame(
            player,
            ui,
            &mut self.presentation,
            world,
            true,
            now_millis,
            ItemIconFrames::default(),
        );
        self.presentation
            .dress_player_preview(player, ui, world, Default::default(), |stack| {
                world?.canonical_item_stack(stack)
            });
        let prepared = PendingUiPublication {
            inventory: ui.capture_presentation_inventory(player),
            preview: PreviewCapture {
                skin: Some(Arc::clone(&self.skin)),
                ready: true,
                pose: PlayerPreviewPose::of_local_player(world.map(|world| world.local_player())),
                shown: true,
                hands: false,
            },
            item_icons: (None, None),
            now_millis,
            physical_size: size.map(|side| side.max(1).unsigned_abs()),
            dpi_scale: ui::DpiScale::new(1.0).expect("one is a valid scale"),
        };
        render_prepared_ui(
            player,
            ui,
            &mut self.presentation,
            prepared,
            UiRebuildCause::UiRuntime.into(),
        )
        .context("lay out the open screen")?
        .context("a changed screen was not laid out")
    }
}
