//! Drives the real screens over local carriers; without them each test says what to build.

use super::*;
use crate::input::{InputFocus, InputHost, MenuEvent};
use crate::sdl::{SdlEvent, TypedText};
use crate::session::{death::Death, item_facts, items::PlayerItems, test_world};
use assets::RuntimeUiAssets;
use client_ui::test_support::rasterize;
use client_ui::ui_runtime::presentation::forms::container_screen_reference;
use client_ui::ui_runtime::presentation::inventory_pointer::InventoryScreen;
use client_ui::ui_runtime::sign_editor::SignEdit;
use client_world::{CommittedUiEvent, WorldAuthority};
use inventory::inventory_ledger::{
    InventoryTarget, PERSONAL_INVENTORY_WINDOW_TYPE, WORKBENCH_WINDOW_TYPE,
};
use protocol::test_support::recipes::{
    CraftingDataFixture, IngredientFixture, OutputFixture, RecipeFixture,
};
use protocol::{
    ContainerCloseEvent, ContainerIdentity, ContainerOpenEvent, CreativeCategory,
    CreativeContentEvent, CreativeGroup, CreativeItem, DeathInfoEvent, InventoryAuthority,
    InventoryContentEvent, InventoryEvent, ItemRegistryEvent, NetworkItemStack, PlayerGameMode,
    UiEvent, WindowKind,
};
use protocol_ids::WindowType;
use semantic_input::InputMode;
use std::collections::BTreeSet;
use std::path::PathBuf;
use test_time::eventually;
use ui_screens::container_actions::{InventoryCellHit, Widget};
use ui_screens::sign_editor::{SIGN_SCREEN, SIGN_TEXT_BOXES};
use world::NbtCompound;

const SIZE: [i32; 2] = [1280, 720];
const SESSION: u64 = 1;
/// A whole tick, because an untouched screen only changes with the next one.
const FRAME_MILLIS: u64 = TICK_MILLIS;
const POTION: &str = "minecraft:potion";
const SWIFTNESS: u32 = 14;
const STRENGTH: u32 = 31;
const SCANCODE_A: u16 = 0x04;
const SCANCODE_ENTER: u16 = 0x28;
const SCANCODE_BACKSPACE: u16 = 0x2a;
const SCANCODE_CONTROL: u16 = 0xe0;
const SCANCODE_SHIFT: u16 = 0xe1;
/// Controller buttons as SDL numbers them.
const PAD_A: u8 = 0;
const PAD_RIGHT: u8 = 14;

/// The locally built carriers, or a note about what the test needs.
pub(crate) fn local_assets() -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(carriers::COMPILED_DIR);
    for carrier in [
        &carriers::WORLD,
        &carriers::HUD,
        &carriers::ICON,
        &carriers::UI,
        &carriers::LANG,
        &carriers::STARTER_SKINS,
    ] {
        let path = dir.join(carrier.output);
        if !path.is_file() {
            eprintln!("skipping: missing {}; run `make assets`", path.display());
            return None;
        }
    }
    Some(dir)
}

pub(crate) fn icons(dir: &Path) -> Arc<RuntimeIconCatalog> {
    let bytes = std::fs::read(dir.join(carriers::ICON.output)).unwrap();
    Arc::new(RuntimeIconCatalog::decode(&bytes).unwrap())
}

pub(crate) fn hud(dir: &Path) -> Arc<RuntimeHudCatalog> {
    let bytes = std::fs::read(dir.join(carriers::HUD.output)).unwrap();
    Arc::new(RuntimeHudCatalog::decode(&bytes).unwrap())
}

fn load(dir: &Path, skin: Arc<[u8]>) -> Screens {
    Screens::load(dir, hud(dir), icons(dir), skin, item_facts::load(dir)).unwrap()
}

/// A player standing in a world with every vanilla item, before any screen is open.
struct Game {
    items: PlayerItems,
    world: WorldAuthority,
    registry: ItemRegistryEvent,
    screens: Screens,
    sequence: u64,
    now_millis: u64,
    input: InputHost,
}

impl Game {
    fn new(dir: &Path, mode: PlayerGameMode) -> Self {
        let registry = ItemRegistryEvent {
            entries: protocol::vanilla_item_registry(),
        };
        let mut player = PlayerState::new(SESSION);
        let authority = InventoryEvent::Authority(InventoryAuthority::Server);
        player
            .inventory
            .publish_local_runtime_id(SESSION, test_world::PLAYER)
            .unwrap();
        assert!(
            player
                .inventory
                .publish_bootstrap_inventory(Some(registry.clone()), authority)
        );
        player.facts.publish_player_game_mode(mode);
        let mut items = PlayerItems::new(player, Instant::now());
        if let Some(language) = load_language(dir) {
            items.ui.set_lang_catalog(language);
        }
        let mut world = WorldAuthority::new(
            protocol::WorldBootstrap {
                local_player_unique_id: 11,
                local_player_runtime_id: test_world::PLAYER,
                dimension: 0,
                player_position: [0.0; 3],
                world_spawn_position: [0; 3],
                air_network_id: 0,
                block_network_ids_are_hashes: false,
            },
            Arc::new(assets::RuntimeAssets::diagnostic()),
            None,
            [0.0; 3],
            None,
        );
        assert!(world.seed_item_registry(registry.clone()));
        let skin = crate::skin::load(Some(dir)).shown;
        Self {
            items,
            world,
            registry,
            screens: load(dir, skin.rgba8.into()),
            sequence: 0,
            now_millis: 1_000,
            input: InputHost::default(),
        }
    }

    fn stack(&self, identifier: &str, metadata: u32, count: u16) -> NetworkItemStack {
        let named = |entry: &&protocol::ItemRegistryEntry| entry.identifier.as_ref() == identifier;
        NetworkItemStack {
            network_id: self.registry.entries.iter().find(named).unwrap().network_id,
            metadata,
            count,
            ..NetworkItemStack::empty()
        }
    }

    /// The server's next inventory message, applied as the client does.
    fn receive(&mut self, event: InventoryEvent) {
        self.sequence += 1;
        let (sequence, world) = (self.sequence, &self.world);
        self.items.ingest_inventory_event(sequence, world, event);
        let PlayerItems { player, ui, .. } = &mut self.items;
        ui.synchronize_crafting_frontier(player, SESSION, Some((1, 0, Some(sequence))));
        ui.drain_pending_inventory(player);
    }

    /// The server's stacks for the first slots of a window of `count`.
    fn receive_slots(&mut self, window: i8, mut slots: Vec<NetworkItemStack>, count: usize) {
        for (slot, stack) in slots.iter_mut().enumerate() {
            stack.stack_network_id = 100 * i32::from(window) + slot as i32 + 1;
        }
        slots.resize(count, NetworkItemStack::empty());
        self.receive(InventoryEvent::Content(InventoryContentEvent {
            container: ContainerIdentity::window(window.into()),
            slots: slots.into(),
            storage_item: NetworkItemStack::empty(),
        }));
    }

    fn receive_player_slots(&mut self, slots: Vec<NetworkItemStack>) {
        self.receive_slots(0, slots, protocol::PLAYER_INVENTORY_SLOTS.into());
    }

    fn receive_window(&mut self, window: i8, window_type: i8) {
        self.receive(InventoryEvent::Open(ContainerOpenEvent {
            container: ContainerIdentity::window(window.into()),
            window_type,
            position: [0, 64, 0],
            runtime_entity_id: -1,
        }));
    }

    fn close_window(&mut self, window: i8, window_type: i8) {
        self.receive(InventoryEvent::Close(ContainerCloseEvent {
            container: ContainerIdentity::window(window.into()),
            window_type,
            server_initiated: true,
        }));
    }

    /// The server's recipe for one oak log to become `output`.
    fn receive_log_recipe(&mut self, output: &str) {
        let output = self.stack(output, 0, 1).network_id;
        let recipe = RecipeFixture {
            net_id: 1,
            ..RecipeFixture::shapeless(
                "test:log",
                vec![IngredientFixture::named("minecraft:oak_log", 0)],
                vec![OutputFixture::new(output, 1)],
            )
        };
        let recipes = CraftingDataFixture::clearing(vec![recipe]).update();
        self.receive(InventoryEvent::Recipes(recipes));
    }

    /// The server's list of free items, which every game mode gets.
    fn receive_free_items(&mut self, items: &[NetworkItemStack]) {
        let items = (1..).zip(items).map(|(id, stack)| CreativeItem {
            creative_network_id: id,
            stack: stack.clone(),
            group: 0,
        });
        self.receive(InventoryEvent::Creative(CreativeContentEvent {
            groups: [CreativeGroup {
                category: CreativeCategory::Items,
                name: "".into(),
                icon: None,
            }]
            .into(),
            items: items.collect(),
            skipped: 0,
        }));
    }

    /// The player opens the inventory and the server agrees, before the next frame.
    fn request_inventory(&mut self) {
        let PlayerItems { player, ui, .. } = &mut self.items;
        ui.toggle_inventory(player, Some(self.world.inventory_ui()));
        ui.inventory_ledger_mut(player).mark_transport_enqueued(0);
        self.receive_window(7, PERSONAL_INVENTORY_WINDOW_TYPE);
    }

    fn open_inventory(&mut self) {
        self.request_inventory();
        for _ in 0..3 {
            self.step(&[]);
        }
    }

    /// The player closes the inventory and the server agrees.
    fn close_inventory(&mut self) {
        let PlayerItems { player, ui, .. } = &mut self.items;
        ui.toggle_inventory(player, Some(self.world.inventory_ui()));
        self.close_window(7, PERSONAL_INVENTORY_WINDOW_TYPE);
    }

    fn frame(&mut self) -> UiRenderInput {
        self.now_millis += FRAME_MILLIS;
        self.frame_now()
    }

    /// How often the screen is laid out for a frame without any time since the last one.
    fn layouts(&mut self) -> u64 {
        let before = self.screens.presentation.frames_built();
        self.frame_now();
        self.screens.presentation.frames_built() - before
    }

    fn frame_now(&mut self) -> UiRenderInput {
        let PlayerItems { player, ui, .. } = &mut self.items;
        let world = Some(self.world.inventory_ui());
        self.screens
            .frame(player, ui, world, self.now_millis, SIZE)
            .unwrap()
    }

    /// One frame of the game in which the devices send `events`.
    fn step(&mut self, events: &[SdlEvent]) {
        self.act(events);
        if self.items.screen_open() {
            self.frame();
        }
    }

    /// Lets the devices send `events` to the screen.
    fn act(&mut self, events: &[SdlEvent]) {
        let typing = self.items.typing();
        self.input
            .ingest_live(events, false, InputFocus::Screen { typing });
        let devices = Devices {
            input: &self.input.screen,
            sticks: self.input.sticks(),
            mouse: self.input.mouse_pos,
            window: SIZE,
            now_millis: self.now_millis,
            seconds: FRAME_MILLIS as f32 / 1_000.0,
        };
        let PlayerItems { player, ui, .. } = &mut self.items;
        self.screens.drive(player, ui, &devices);
    }

    /// The cells on the screen that `wanted` accepts, in reading order.
    fn cells(&self, wanted: impl Fn(InventoryCellHit) -> bool) -> Vec<InventoryCellHit> {
        let mut cells = self.screens.presentation.engine_container_cells();
        cells.retain(|(hit, _)| wanted(*hit));
        cells.sort_by(|(_, a), (_, b)| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
        cells.into_iter().map(|(hit, _)| hit).collect()
    }

    /// Where `cell` is in the window.
    fn place_of(&self, cell: InventoryCellHit) -> [f32; 2] {
        let presentation = &self.screens.presentation;
        let size = SIZE.map(i32::unsigned_abs);
        let rows = (0..SIZE[1]).step_by(8);
        rows.flat_map(|y| (0..SIZE[0]).step_by(8).map(move |x| [x as f32, y as f32]))
            .find(|[x, y]| {
                let point = ui::UiPoint::new(*x, *y).unwrap();
                let gui = presentation.inventory_gui_point(point, size, 1.0);
                gui.and_then(|gui| presentation.engine_container_hit(gui)) == Some(cell)
            })
            .unwrap_or_else(|| panic!("{cell:?} is not on the screen"))
    }

    fn point_at(&mut self, cell: InventoryCellHit) {
        let [x, y] = self.place_of(cell);
        self.step(&[SdlEvent::MouseMotion {
            x,
            y,
            dx: 1.0,
            dy: 1.0,
        }]);
    }

    /// Presses or lets go of the left mouse button where the pointer is.
    fn mouse_button(&mut self, pressed: bool) {
        let [x, y] = self.input.mouse_pos;
        self.step(&[SdlEvent::MouseButton {
            button: 1,
            pressed,
            x,
            y,
        }]);
    }

    fn click(&mut self, cell: InventoryCellHit) {
        self.point_at(cell);
        self.mouse_button(true);
        self.mouse_button(false);
    }

    fn tap_pad(&mut self, button: u8) {
        for pressed in [true, false] {
            self.step(&[SdlEvent::ControllerButton {
                instance_id: 1,
                button,
                pressed,
            }]);
        }
    }

    /// The identifier, metadata and count that the HUD shows in each hotbar slot.
    fn hotbar(&self) -> Vec<Option<(String, u32, u16)>> {
        self.items
            .hotbar_views()
            .map(|view| view.map(|view| (view.identifier, view.metadata, view.count)))
            .into()
    }

    fn holding(&self) -> Option<&NetworkItemStack> {
        self.items.player.inventory.ledger().cursor_stack()
    }

    /// The name of the open screen in Bedrock's files.
    fn reference(&self) -> &'static str {
        let PlayerItems { player, ui, .. } = &self.items;
        if ui.sign_editor().is_open() {
            return SIGN_SCREEN;
        }
        container_screen_reference(player, ui).unwrap()
    }

    /// Opens an empty sign, as the server does once `block` stands.
    fn open_sign(&mut self, block: &str) {
        let edit = SignEdit::new([0, 64, 0], true, NbtCompound::default());
        let editor = self.items.ui.sign_editor_mut();
        editor.open(edit.with_block(Some(block)));
        self.step(&[]);
    }

    /// Whether the player has asked to put the sign away since the last call.
    fn is_done_writing(&mut self) -> bool {
        self.items.ui.sign_editor_mut().take_finish_request()
    }

    fn screen(&self) -> InventoryScreen {
        InventoryScreen::of_runtime(&self.items.player, &self.items.ui)
    }
}

fn key(scancode: u16) -> SdlEvent {
    SdlEvent::Key {
        scancode,
        pressed: true,
        repeat: false,
    }
}

fn typed(text: &str) -> SdlEvent {
    SdlEvent::Text(TypedText::of(text))
}

/// A letter of six pixels.
const WIDE: &str = "w";
/// The board of the first is 90 pixels wide, that of the second 60.
const SIGNS: [&str; 2] = ["minecraft:standing_sign", "minecraft:spruce_hanging_sign"];

/// Whether `cell` belongs to the list beside or above the player's own slots.
fn is_listed(cell: InventoryCellHit) -> bool {
    matches!(
        cell,
        InventoryCellHit::RecipeBook(_) | InventoryCellHit::CreativeGrid(_)
    )
}

#[test]
fn a_potion_keeps_its_kind_from_the_list_to_the_hotbar() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Creative);
    let kinds = [0, SWIFTNESS, STRENGTH];
    game.receive_free_items(&kinds.map(|kind| game.stack(POTION, kind, 1)));
    game.receive_player_slots(Vec::new());
    game.open_inventory();
    let listed = game.cells(is_listed);
    assert_eq!(listed.len(), kinds.len());
    for (slot, cell) in (0..).zip(listed) {
        game.click(cell);
        game.click(InventoryCellHit::Player(slot));
    }

    let hotbar: Vec<_> = game.hotbar().into_iter().flatten().collect();
    let taken: Vec<_> = hotbar
        .iter()
        .map(|(item, kind, _)| (&**item, *kind))
        .collect();
    assert_eq!(taken, kinds.map(|kind| (POTION, kind)));
    let icons = icons(&dir);
    let pictures = kinds.map(|kind| &icons.lookup(POTION, kind).unwrap().rgba8);
    assert!(pictures[0] != pictures[1] && pictures[1] != pictures[2]);
    let names = [0, 1, 2].map(|slot| {
        let mode = game.items.game_mode();
        let inventory = &mut game.items.player.inventory;
        inventory.queue_local_hotbar_selection(slot, mode);
        game.items.prune_transient(Instant::now());
        game.items.selected_label.clone().unwrap().0
    });
    let wanted = ["Water Bottle", "Potion of Swiftness", "Potion of Strength"];
    assert_eq!(names, wanted);
}

#[test]
fn survival_offers_recipes_and_no_free_items() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    let free = ["minecraft:diamond_block", "minecraft:oak_planks"];
    game.receive_free_items(&free.map(|item| game.stack(item, 0, 1)));
    game.receive_log_recipe("minecraft:oak_planks");
    game.receive_player_slots(vec![game.stack("minecraft:oak_log", 0, 2)]);
    game.open_inventory();
    assert_eq!(game.screen(), InventoryScreen::Personal);

    let listed = game.cells(is_listed);
    assert_eq!(listed.len(), 1, "one recipe and no free item");
    game.click(listed[0]);
    let PlayerItems { player, .. } = &game.items;
    let ledger = player.inventory.ledger();
    let laid_out: Vec<_> = (0..=u8::MAX)
        .filter_map(|slot| ledger.target_stack(InventoryTarget::Craft(slot)))
        .map(|stack| stack.network_id)
        .collect();
    assert_eq!(laid_out, [game.stack("minecraft:oak_log", 0, 1).network_id]);
    assert!(game.holding().is_none());
}

#[test]
fn a_controller_moves_stacks_between_slots() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(vec![game.stack("minecraft:bread", 0, 5)]);
    game.items.ui.set_input_mode(InputMode::GamePad);
    game.open_inventory();
    game.point_at(InventoryCellHit::Player(0));

    game.tap_pad(PAD_A);
    assert_eq!(game.holding().map(|stack| stack.count), Some(5));
    game.tap_pad(PAD_RIGHT);
    game.tap_pad(PAD_A);
    assert!(game.holding().is_none());
    let bread = Some(("minecraft:bread".to_owned(), 0, 5));
    assert_eq!(game.hotbar()[..3], [None, bread, None]);
}

#[test]
fn typing_after_select_all_replaces_the_searched_text() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Creative);
    game.receive_free_items(&[game.stack(POTION, 0, 1)]);
    game.receive_player_slots(Vec::new());
    game.open_inventory();
    game.click(InventoryCellHit::CreativeSearch);
    let search = |game: &Game| game.items.ui.screen_state().search.to_string();
    game.step(&["b", "e", "d"].map(typed));
    assert_eq!(search(&game), "bed");
    // All of it can arrive in one frame.
    game.step(&[
        key(SCANCODE_CONTROL),
        key(SCANCODE_A),
        typed("p"),
        typed("o"),
    ]);
    assert_eq!(search(&game), "po");
}

#[test]
fn the_close_button_closes_where_it_was_pressed() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(Vec::new());
    game.open_inventory();
    let close = InventoryCellHit::Widget(Widget::Close);
    game.point_at(close);
    game.mouse_button(true);
    game.point_at(InventoryCellHit::Player(0));
    game.mouse_button(false);
    assert!(game.items.ui.inventory_open());
    game.click(close);
    assert!(!game.items.ui.inventory_open());
}

#[test]
fn shift_clicked_coal_becomes_fuel() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    let coal = game.stack("minecraft:coal", 0, 5);
    game.receive_player_slots(vec![coal.clone()]);
    game.receive_window(11, WindowType::Furnace.wire_value());
    game.receive_slots(11, Vec::new(), 3);
    for _ in 0..3 {
        game.step(&[]);
    }
    game.step(&[key(SCANCODE_SHIFT)]);
    game.click(InventoryCellHit::Player(0));
    let ledger = game.items.player.inventory.ledger();
    let [input, fuel] = [0, 1].map(|slot| ledger.storage_stack(slot));
    assert!(input.is_none_or(NetworkItemStack::is_empty));
    let fuel = fuel.map(|stack| (stack.network_id, stack.count));
    assert_eq!(fuel, Some((coal.network_id, coal.count)));
}

#[test]
fn the_figure_wears_the_players_skin() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(Vec::new());
    game.open_inventory();
    let red_pixels = |game: &mut Game| {
        let picture = rasterize(&game.frame());
        let is_red = |rgba: [u8; 4]| rgba[0] >= 100 && rgba[1..3] == [0, 0];
        picture.pixels().filter(|pixel| is_red(pixel.0)).count()
    };
    let without_a_red_skin = red_pixels(&mut game);
    let red = [200, 0, 0, 255].repeat(64 * 64);
    game.screens = load(&dir, red.into());
    assert!(red_pixels(&mut game) > without_a_red_skin + 1_000);
}

#[test]
fn the_closed_inventory_gets_ready_to_open() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(Vec::new());
    eventually("the closed inventory to be built", || {
        game.frame();
        game.screens.presentation.engine_container_resolves() == 1
    });
    game.open_inventory();
    assert_eq!(
        game.cells(|cell| cell == InventoryCellHit::Player(0)).len(),
        1
    );
    assert_eq!(game.screens.presentation.engine_container_resolves(), 1);
}

#[test]
fn a_screen_appears_in_place() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(Vec::new());
    game.frame();
    game.request_inventory();
    game.frame();
    let first = game.screens.presentation.engine_container_cells();
    assert!(!first.is_empty());
    game.now_millis += 1_000;
    game.frame();
    assert_eq!(game.screens.presentation.engine_container_cells(), first);
}

/// Laying a screen out takes the console longer than all else in a frame.
#[test]
fn an_untouched_screen_is_laid_out_once_a_tick() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(Vec::new());
    game.open_inventory();
    let [x, y] = [20.0, 20.0];
    let [dx, dy] = [0.0, 0.0];
    let [press, release] = [true, false].map(|pressed| SdlEvent::MouseButton {
        button: 1,
        pressed,
        x,
        y,
    });
    let pad = SdlEvent::ControllerButton {
        instance_id: 1,
        button: PAD_RIGHT,
        pressed: true,
    };
    for event in [
        SdlEvent::MouseMotion { x, y, dx, dy },
        press,
        release,
        SdlEvent::MouseWheel { dy: 1 },
        key(SCANCODE_SHIFT),
        key(SCANCODE_A),
        pad,
    ] {
        game.act(&[event]);
        assert_eq!(game.layouts(), 1, "{event:?}");
        game.act(&[]);
        assert_eq!(game.layouts(), 0, "after {event:?}");
    }
    for (value, layouts) in [(1.0, 1), (0.1, 0)] {
        game.act(&[SdlEvent::ControllerAxis {
            instance_id: 1,
            axis: 0,
            value,
        }]);
        game.act(&[]);
        assert_eq!(game.layouts(), layouts, "the stick rests at {value}");
    }

    game.now_millis += TICK_MILLIS - 1;
    assert_eq!(game.layouts(), 0);
    game.now_millis += 1;
    assert_eq!(game.layouts(), 1, "a tick later");
}

#[test]
fn another_screen_shows_at_once() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(Vec::new());
    game.open_inventory();
    assert_eq!(game.layouts(), 0);
    game.close_inventory();
    assert_eq!(game.layouts(), 1, "no screen");
    let mut death = Death::new(false);
    death.advance(10.0);
    for button in ["the first button", "the second button"] {
        game.screens.show_menu(Some(death.view()));
        assert_eq!(game.layouts(), 1, "{button}");
        assert_eq!(game.layouts(), 0, "still {button}");
        death.drive(&[MenuEvent::Down], None, |_| None);
    }
}

#[test]
fn the_cut_down_font_keeps_every_letter() {
    let Some(dir) = local_assets() else { return };
    let full = startup::load_font_assets(&dir.join(carriers::WORLD.output)).unwrap();
    let full = full.into_runtime();
    let kept = trim::keep_alphabets(&full);
    for letter in ('!'..='\u{24f}').chain('Α'..='я') {
        let [wanted, found] = [&*full, &kept].map(|font| font.glyph(letter).is_some());
        assert_eq!(found, wanted, "{letter}");
    }
    let size = |font: &RuntimeFontCatalog| -> usize {
        font.pages()
            .iter()
            .map(|page| page.pixels.bytes().len())
            .sum()
    };
    assert!(size(&kept) * 4 < size(&full));
}

#[test]
fn the_cut_down_files_resolve_every_screen_alike() {
    let Some(dir) = local_assets() else { return };
    let full = require_ui_assets(&dir.join(carriers::WORLD.output)).unwrap();
    let screens = trim::shown_screens();
    let kept = trim::keep_screens(&full.assets, &screens).unwrap();
    let size = |assets: &RuntimeUiAssets| -> usize {
        assets.ui_files().iter().map(|f| f.bytes.len()).sum()
    };
    assert!(size(&kept) * 10 < size(&full.assets));
    let [full, kept] = [&full.assets, &kept].map(|assets| {
        let files = assets.ui_files().iter();
        json_ui::Catalog::from_files(files.map(|file| (&*file.path, &*file.bytes))).unwrap()
    });
    let context = ui_screens::menu_screens::retail_context()
        .with_var("sign_text_multiline", SIGN_TEXT_BOXES[0].into());
    for screen in screens {
        let [wanted, found] =
            [&full, &kept].map(|files| json_ui::resolve(files, screen, &context).control);
        assert!(wanted.is_some(), "{screen}");
        assert!(found == wanted, "{screen} differs");
    }
}

#[test]
fn the_cut_down_files_draw_every_screen_alike() {
    let Some(dir) = local_assets() else { return };
    let ui = require_ui_assets(&dir.join(carriers::WORLD.output)).unwrap();
    let kept = Arc::new(trim::keep_screens(&ui.assets, &trim::shown_screens()).unwrap());
    let font = startup::load_font_assets(&dir.join(carriers::WORLD.output)).unwrap();
    let font = font.into_runtime();
    let alphabets = Arc::new(trim::keep_alphabets(&font));
    let mut drawn = BTreeSet::new();
    for mode in [PlayerGameMode::Creative, PlayerGameMode::Survival] {
        let mut games = [(&ui.assets, &font), (&kept, &alphabets)].map(|(assets, font)| {
            let mut game = Game::new(&dir, mode);
            let files = PreparedJsonUi::from_loaded(LoadedUiAssets {
                assets: Arc::clone(assets),
                item_glint: Arc::clone(&ui.item_glint),
            });
            let files = files.unwrap();
            let skin = Arc::clone(&game.screens.skin);
            let work = ImageWork::inline();
            let font = Arc::clone(font);
            game.screens = Screens::new(font, files, hud(&dir), icons(&dir), skin, work).unwrap();
            let items = ["minecraft:oak_log", "minecraft:oak_planks", POTION];
            let items = items.map(|item| game.stack(item, 0, 1));
            game.receive_free_items(&items);
            game.receive_log_recipe("minecraft:oak_planks");
            game.receive_player_slots(items.to_vec());
            game.open_inventory();
            Box::new(game)
        });
        let mut compare = |games: &mut [Box<Game>; 2]| {
            let screen = games[0].reference();
            let [full, kept] = games.each_mut().map(|game| rasterize(&game.frame()));
            // A pixel on the edge between two texels may round to either.
            let different = kept.enumerate_pixels().filter(|&(x, y, pixel)| {
                let rows = y.saturating_sub(1)..=y + 1;
                let mut around =
                    rows.flat_map(|y| (x.saturating_sub(1)..=x + 1).map(move |x| (x, y)));
                !around.any(|(x, y)| full.get_pixel_checked(x, y) == Some(pixel))
            });
            let different = different.count();
            assert_eq!(different, 0, "pixels of {screen} in {mode:?}");
            drawn.insert(screen);
        };
        compare(&mut games);
        if mode == PlayerGameMode::Creative {
            continue;
        }
        for game in &mut games {
            game.close_inventory();
        }
        for window_type in i8::MIN..=i8::MAX {
            let sizes = match WindowKind::from_window_type(window_type) {
                None | Some(WindowKind::Lectern) => continue,
                Some(WindowKind::Storage) => &[27, 54],
                Some(kind) if kind.is_ui_backed() => &[0][..],
                Some(kind) => &kind.content_lengths()[..1],
            };
            for &slots in sizes {
                for game in &mut games {
                    let stack = game.stack("minecraft:oak_log", 0, 3);
                    game.receive_window(12, window_type);
                    if slots > 0 {
                        game.receive_slots(12, vec![stack], slots);
                    }
                    for _ in 0..3 {
                        game.step(&[]);
                    }
                }
                compare(&mut games);
                for game in &mut games {
                    game.close_window(12, window_type);
                }
            }
        }
        for sign in SIGNS {
            for game in &mut games {
                game.open_sign(sign);
                game.step(&[typed("Moi")]);
            }
            compare(&mut games);
        }
    }
    let undrawn: Vec<_> = trim::shown_screens().difference(&drawn).copied().collect();
    let needs_more_than_a_window = [
        "book.book_screen",
        "chest.barrel_screen",
        "chest.ender_chest_screen",
        "chest.shulker_box_screen",
        "hud.hud_screen",
        "hud_crosshair.hud_crosshair_screen",
    ];
    assert_eq!(undrawn, needs_more_than_a_window);
}

#[test]
fn a_workbench_opens_with_its_larger_grid() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.receive_player_slots(Vec::new());
    game.receive_window(10, WORKBENCH_WINDOW_TYPE);
    game.step(&[]);
    assert_eq!(game.screen(), InventoryScreen::Workbench);
    let presentation = &game.screens.presentation;
    let cells = presentation.engine_container_cells();
    let grid = cells
        .iter()
        .filter(|(cell, _)| matches!(cell, InventoryCellHit::Craft(_)));
    assert_eq!(grid.count(), 9);
}

#[test]
fn a_sign_takes_four_lines_as_wide_as_its_board() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    for (sign, letters) in SIGNS.into_iter().zip([15, 10]) {
        game.open_sign(sign);
        for line in 0..4 {
            game.step(&[typed("x"), key(SCANCODE_BACKSPACE)]);
            for _ in 0..20 {
                game.step(&[typed(WIDE)]);
            }
            assert!(!game.is_done_writing(), "{sign}, line {line}");
            game.step(&[key(SCANCODE_ENTER)]);
        }
        // Enter on the last line ends the writing.
        assert!(game.is_done_writing());
        let written = game.items.ui.sign_editor_mut().close().unwrap().text();
        assert_eq!(written, vec![WIDE.repeat(letters); 4].join("\n"), "{sign}");
    }
}

#[test]
fn a_click_beside_a_sign_ends_the_writing() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.open_sign(SIGNS[0]);
    let empty = game.frame();
    game.step(&[typed("Moi")]);
    assert_ne!(game.frame().vertices, empty.vertices, "the text shows");
    for (place, ends) in [([640.0, 340.0], false), ([20.0, 20.0], true)] {
        game.input.mouse_pos = place;
        game.mouse_button(true);
        assert_eq!(game.is_done_writing(), ends, "a click at {place:?}");
        game.mouse_button(false);
    }
}

/// The bundled server ends the session over a longer text.
#[test]
fn a_sign_takes_no_more_text_than_the_server() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.open_sign(SIGNS[0]);
    // The key left of 1 on a Nordic keyboard. Formatting takes no room on the board.
    for _ in 0..200 {
        game.step(&[typed("§")]);
    }
    let text = game.items.ui.sign_editor().active().unwrap().text();
    assert_eq!(text.len(), 256);
}

#[test]
fn the_dead_read_why_and_can_click_both_buttons() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    game.items.ui.set_lang_catalog(load_language(&dir).unwrap());
    let in_the_world = game.frame();
    let mut death = Death::new(false);
    death.advance(10.0);
    game.screens.show_menu(Some(death.view()));
    let without_reason = game.frame();

    let event = UiEvent::DeathInfo(DeathInfoEvent {
        message: "death.attack.lava".into(),
        parameters: ["Alex".into()].into(),
    });
    let now = Instant::now();
    let sequence = 1_000;
    game.items
        .commit_ui_event(CommittedUiEvent::Ui { sequence, event }, now);
    assert_eq!(game.items.ui.death_reason(), "Alex tried to swim in lava");
    assert!(game.frame().vertices.len() > without_reason.vertices.len());

    let rows = (0..SIZE[1]).step_by(8).map(|y| [640.0, y as f32]);
    let mut buttons: Vec<_> = rows
        .filter_map(|point| game.screens.menu_button_at(point))
        .collect();
    buttons.dedup();
    let wanted = [MenuAction::Respawn, MenuAction::OpenDeathGameMenu];
    assert_eq!(buttons, wanted);

    game.screens.show_menu(None);
    assert_eq!(game.frame().vertices.len(), in_the_world.vertices.len());
    assert_eq!(game.screens.menu_button_at([640.0, 510.0]), None);
}

#[test]
fn sleepers_lie_in_the_dark_until_they_leave_the_bed() {
    let Some(dir) = local_assets() else { return };
    let mut game = Game::new(&dir, PlayerGameMode::Survival);
    let awake = game.frame();
    let sleep = |game: &mut Game, bed| {
        let event = test_world::sleep(bed);
        let sequence = Some(game.now_millis);
        game.world.apply_ordered_event(event, sequence).unwrap();
        game.frame();
    };
    sleep(&mut game, Some([0, 1, 0]));
    assert!(game.items.screen_open());
    game.now_millis += 3_000;
    game.frame();
    assert!(game.screens.darkened_by_sleep(game.now_millis));

    let (_, button) = game.screens.presentation.bed_hits()[0];
    let (low, high) = (button.min(), button.max());
    let middle = [(low.x() + high.x()) / 2.0, (low.y() + high.y()) / 2.0];
    for (place, leaves) in [([10.0, 10.0], false), (middle, true)] {
        game.input.mouse_pos = place;
        game.mouse_button(true);
        game.mouse_button(false);
        assert_eq!(game.items.ui.wake_requested(), leaves, "at {place:?}");
    }

    sleep(&mut game, None);
    assert!(!game.items.screen_open());
    assert!(game.screens.darkened_by_sleep(game.now_millis));
    game.now_millis += 1_000;
    assert!(!game.screens.darkened_by_sleep(game.now_millis));
    assert_eq!(game.frame().vertices.len(), awake.vertices.len());
}
