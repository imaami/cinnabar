//! Plays whole ticks of a world over a network whose packets the test reads.

mod particle_tests;
mod sound_tests;
mod weather_tests;

use super::backdrop::Place;
use super::happenings::Happenings;
use super::objects::HandView;
use super::particles::{self, Particles};
use super::test_world::{PLAYER, air_column, block_change, column_of_air, receive, sleep, wire_id};
use super::world_state::{ActiveWorld, BootstrapParams};
use super::{hand, item_facts};
use crate::audio::SoundOrder;
use crate::gles::sky::Storm;
use crate::input::{InputHost, MenuEvent};
use crate::screens::tests::local_assets;
use assets::equipment::CompiledItemUseOverlay;
use assets::{
    EquipmentItemFacts, LangEntry, RuntimeAssets, RuntimeEquipmentCatalog, RuntimeLangCatalog,
    carriers, encode_equipment_catalog_with_use_profiles,
};
use client_session::{CapturedPackets, NetworkHandle};
use client_world::{CommittedControlEvent, CommittedUiEvent, ResolvedServerPosition};
use glam::Vec3;
use inventory::inventory_ledger::{InventoryTarget, PlayerInventorySlot};
use launcher::menu::MenuAction;
use meshing::CameraMedium;
use protocol::test_support::packets::{sign_edit, swing};
use protocol::test_support::transactions::{ItemUseAction, TransactionBody, observe_transaction};
use protocol::{
    ARMOR_SLOTS, ARMOR_WINDOW_ID, ActorAttribute, ActorEffectAction, ActorEffectEvent, ActorEvent,
    ActorKind, ActorSpawnEvent, ActorUseAction, BaseGameVersion, ChangeDimensionEvent,
    CommandOutputEvent, CommandOutputMessage, ContainerIdentity, DeathRules, GameModeUpdate,
    InventoryAuthority, InventoryContentEvent, InventoryEvent, ItemRegistryEvent,
    NETHER_DIMENSION_ID, NetworkItemStack, OVERWORLD_DIMENSION_ID, OpenSignEvent,
    PLAYER_INVENTORY_SLOTS, PLAYER_INVENTORY_WINDOW_ID, Packet, PhysicsSendIdentity,
    PlayerGameMode, RespawnEvent, TextCategory, TextEvent, TextKind, UiEvent, WorldBootstrap,
    WorldEnvironmentBootstrap, WorldEvent, session_wire,
};
use protocol_ids::Effect;
use semantic_input::{Action, ActionPhase, ActionSnapshot, identity::InputSequence};
use simulation_clock::{PhysicsTick, identity::SessionGeneration};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use world::BlockEntityNbt;

const SESSION: u64 = 1;
/// The eye of a player who stands on the floor, whose top is at y = 1.
const EYE: [f32; 3] = [8.5, 2.62001, 8.5];
const SOMEONE: u64 = 7;
const UP: [f32; 2] = [-89.0, 0.0];
const SOUTH: [f32; 2] = [0.0, 0.0];
const EAST: [f32; 2] = [0.0, -90.0];
/// Looks at whoever [`Play::spawn_someone`] put there.
const SOMEONE_IN_VIEW: [f32; 2] = [25.0, 0.0];
/// Looks at the top of the floor, two blocks to the west.
const WEST_FLOOR: [f32; 2] = [39.0, 90.0];
/// The block there.
const AIMED: [i32; 3] = [6, 0, 8];
const BREAD: &str = "minecraft:bread";
/// The ticks a meal or a drink takes.
const MEAL: u32 = 32;

/// A player on a stone floor under an open sky.
struct Play {
    world: Box<ActiveWorld>,
    net: NetworkHandle<usize>,
    sent: CapturedPackets,
    actions: ActionSnapshot,
    registry: ItemRegistryEvent,
    inventory_events: u64,
    /// Whether the next tick drops one item or the whole stack.
    drop_item: Option<bool>,
    ticks_per_frame: u32,
    /// The names of all sounds that were not checked yet.
    sounds: Vec<Arc<str>>,
    particles: Option<Particles>,
}

impl Play {
    fn new(mode: PlayerGameMode) -> Self {
        Self::with(mode, RuntimeAssets::diagnostic())
    }

    fn with(mode: PlayerGameMode, art: RuntimeAssets) -> Self {
        let registry = ItemRegistryEvent {
            entries: protocol::vanilla_item_registry(),
        };
        let (net, sent) = NetworkHandle::stub_capturing_packets();
        let net = net.for_session(SESSION);
        let params = BootstrapParams {
            session_generation: SessionGeneration::new(SESSION),
            identity: session_wire::SessionIdentity {
                display_name: "Player".to_owned(),
                xuid: String::new(),
                uuid: String::new(),
            },
            world: WorldBootstrap {
                dimension: 0,
                local_player_runtime_id: PLAYER,
                local_player_unique_id: PLAYER as i64,
                player_position: EYE,
                world_spawn_position: [0; 3],
                air_network_id: protocol_ids::SEQUENTIAL_AIR_NETWORK_ID,
                block_network_ids_are_hashes: false,
            },
            player_rotation: SOUTH,
            custom_blocks: Default::default(),
            inventory: InventoryEvent::Authority(InventoryAuthority::Server),
            item_registry: Some(registry.clone()),
            player_game_mode: mode,
            world_default_game_mode: GameModeUpdate::Explicit(mode),
            player_game_mode_uses_world_default: false,
            server_authoritative_block_breaking: true,
            rewind_history_size: 40,
            base_game_version: BaseGameVersion::parse("*"),
            overworld_range: protocol::vanilla_dimension_range(0).unwrap(),
            offhand_parity: false,
            environment: WorldEnvironmentBootstrap {
                initial_time: 6_000,
                day_cycle_lock_time: 0,
                daylight_cycle_enabled: true,
                weather_cycle_enabled: true,
                rain_level: 0.0,
                lightning_level: 0.0,
            },
            render_distance: 2,
        };
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates/assets/data");
        let mut world =
            ActiveWorld::from_bootstrap(params, Arc::new(art), Some(&data), &net).unwrap();
        item_facts::install(&mut world, &foods());
        let mut play = Self {
            world: Box::new(world),
            net,
            sent,
            actions: InputHost::default().sample(0.05).0,
            registry,
            inventory_events: 0,
            drop_item: None,
            ticks_per_frame: 1,
            sounds: Vec::new(),
            particles: None,
        };
        play.receive(air_column(&play.world.stream));
        play.lay_floor();
        play.tick(4);
        assert_eq!(play.world.current_eye().y, EYE[1], "the floor holds");
        play
    }

    fn receive(&mut self, event: WorldEvent) {
        receive(&mut self.world.stream, EYE, event);
    }

    fn set_block(&mut self, position: [i32; 3], name: &str) {
        self.receive(block_change(&self.world.stream, position, name));
    }

    /// Puts stone under the player and around them.
    fn lay_floor(&mut self) {
        for x in 6..=10 {
            for z in 6..=12 {
                self.set_block([x, 0, z], "minecraft:stone");
            }
        }
    }

    /// Puts someone two blocks to the south.
    fn spawn_someone(&mut self) {
        self.receive(WorldEvent::Actor(ActorEvent::Spawn(ActorSpawnEvent {
            dimension: 0,
            unique_id: SOMEONE as i64,
            runtime_id: SOMEONE,
            kind: ActorKind::Entity {
                identifier: "minecraft:cow".into(),
            },
            position: [8.5, 1.0, 10.5],
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            head_yaw: 0.0,
            body_yaw: 0.0,
            held_item: Default::default(),
            metadata: [].into(),
            attributes: [].into(),
            properties: [].into(),
            links: [].into(),
        })));
    }

    /// Fills the hotbar from its first slot.
    fn give(&mut self, items: &[(&str, u16)]) {
        let stream = &self.world.stream;
        let stack = |(slot, &(identifier, count)): (usize, &(&str, u16))| {
            let mut entries = self.registry.entries.iter();
            let entry = entries.find(|entry| entry.identifier.as_ref() == identifier);
            NetworkItemStack {
                network_id: entry.unwrap().network_id,
                count,
                stack_network_id: slot as i32 + 1,
                block_runtime_id: wire_id(stream, identifier).unwrap_or_default() as i32,
                ..NetworkItemStack::empty()
            }
        };
        let mut slots: Vec<_> = items.iter().enumerate().map(stack).collect();
        slots.resize(PLAYER_INVENTORY_SLOTS.into(), NetworkItemStack::empty());
        self.receive_slots(PLAYER_INVENTORY_WINDOW_ID, slots);
        let bare = vec![NetworkItemStack::empty(); ARMOR_SLOTS.into()];
        self.receive_slots(ARMOR_WINDOW_ID, bare);
    }

    fn receive_slots(&mut self, window: i32, slots: Vec<NetworkItemStack>) {
        self.inventory_events += 1;
        self.world.items.ingest_inventory_event(
            self.inventory_events,
            self.world.stream.authority(),
            InventoryEvent::Content(InventoryContentEvent {
                container: ContainerIdentity::window(window),
                slots: slots.into(),
                storage_item: NetworkItemStack::empty(),
            }),
        );
    }

    fn set_hunger(&mut self, current: f32) {
        let hunger = ActorAttribute {
            name: "minecraft:player.hunger".into(),
            min: 0.0,
            max: 20.0,
            current,
            default: None,
            modifiers: [].into(),
        };
        let facts = &mut self.world.items.player.facts;
        assert!(facts.apply_hunger_attribute(&hunger));
    }

    /// Lets the server ask for the front of the sign at `position`.
    fn ask_for_sign(&mut self, position: [i32; 3]) {
        self.receive(WorldEvent::OpenSign(OpenSignEvent {
            dimension: 0,
            position,
            front: true,
        }));
        self.world.follow_sign(&self.net);
    }

    /// Runs a frame and returns the positions and records of the signs that go to the server.
    fn sent_signs(&mut self) -> Vec<([i32; 3], Vec<u8>)> {
        self.world.follow_sign(&self.net);
        self.sent.drain().iter().filter_map(sign_edit).collect()
    }

    /// Gives the player `effect` or takes it away.
    fn change_effect(&mut self, effect: Effect, action: ActorEffectAction) {
        self.receive(WorldEvent::ActorEffect(ActorEffectEvent {
            dimension: 0,
            actor_runtime_id: PLAYER,
            action,
            effect_id: effect.wire_value(),
            amplifier: 0,
            particles: true,
            ambient: false,
            duration_ticks: 3_600,
            tick: 0,
        }));
        for event in self.world.stream.take_committed_ui() {
            self.world.items.commit_ui_event(event, Instant::now());
        }
    }

    /// Turns the player, which the next tick aims along.
    fn die(&mut self) {
        let death = CommittedControlEvent::LocalDeath { sequence: 1_000 };
        assert!(!self.world.apply_control(death, &self.net));
    }

    /// The server lays the player into the bed whose pillow is at `bed`, or lets them get up.
    fn sleep(&mut self, bed: Option<[i32; 3]>) {
        self.receive(sleep(bed));
        self.world.follow_sleep(&self.net);
    }

    /// Lets a dead player press keys.
    fn choose(&mut self, events: &[MenuEvent]) -> Option<MenuAction> {
        let death = self.world.death.as_mut().unwrap();
        death.drive(events, None, |_| None)
    }

    /// The server answers a dead player's request.
    fn come_back(&mut self) {
        let respawn = CommittedControlEvent::Respawn {
            sequence: 1_001,
            respawn: RespawnEvent {
                position: EYE,
                state: 1,
                runtime_entity_id: PLAYER,
            },
            resolved: ResolvedServerPosition {
                position: EYE,
                surface_anchor: None,
            },
        };
        assert!(!self.world.apply_control(respawn, &self.net));
    }

    fn face(&mut self, rotation: [f32; 2]) {
        self.world.rotation = rotation;
        self.tick(1);
    }

    fn press(&mut self, action: Action) {
        self.actions.phases[action as usize] = ActionPhase {
            pressed: true,
            held: true,
            released: false,
        };
    }

    fn release(&mut self, action: Action) {
        self.actions.phases[action as usize] = ActionPhase {
            released: true,
            ..Default::default()
        };
    }

    /// Runs `ticks`, whose input the server acknowledges, and returns what was sent.
    fn tick(&mut self, ticks: u32) -> Vec<Sent> {
        let mut sent = Vec::new();
        for tick in 1..=ticks {
            self.step();
            if tick % self.ticks_per_frame == 0 {
                self.show();
            }
            sent.extend(self.sent.drain().iter().filter_map(Sent::read));
        }
        sent
    }

    fn step(&mut self) {
        let sequence = self.actions.frame_sequence.get() + 1;
        self.actions.frame_sequence = InputSequence::new(sequence);
        let drop_item = self.drop_item.take();
        self.world
            .step_tick(&self.actions, drop_item, false, &self.net)
            .unwrap();
        for phase in &mut self.actions.phases {
            phase.pressed = false;
            phase.released = false;
        }
        let ticker = &mut self.world.ticker;
        let identity = PhysicsSendIdentity {
            session_generation: ticker.interaction_authority_identity().0,
            tick: PhysicsTick::new(ticker.completed_tick()),
            admission_id: 0,
            reanchor_epoch: ticker.reanchor_epoch(),
        };
        (0..4_096).any(|admission_id| {
            ticker.acknowledge_physics_send(PhysicsSendIdentity {
                admission_id,
                ..identity
            })
        });
    }

    /// Lets the player hear and see what happened by now.
    fn show(&mut self) {
        let happenings = self.world.take_happenings();
        if let Some(particles) = &mut self.particles {
            let view = particles::view(self.world.curr_eye, self.world.rotation, 1.2, 1.5);
            let seconds = self.ticks_per_frame as f32 * 0.05;
            particles.follow(&self.world, &happenings, &view, seconds);
        }
        for order in self.world.hear(&happenings, &sound_tests::TABLES, || 0.0) {
            let SoundOrder::Start(request) = order else {
                panic!("{order:?}");
            };
            self.sounds.push(request.name);
        }
    }

    /// Holds the key that walks ahead, or lets go of it.
    fn walk(&mut self, ahead: bool) {
        let movement = [0.0, f32::from(u8::from(ahead))];
        self.actions.movement = movement;
        self.actions.raw_movement = movement;
    }

    /// Presses a button for a single tick.
    fn tap(&mut self, action: Action) -> Vec<Sent> {
        self.press(action);
        let mut sent = self.tick(1);
        self.release(action);
        sent.extend(self.tick(1));
        sent
    }

    /// What a frame shows of the player's hand at the end of the last tick.
    fn hand(&self) -> HandView {
        hand::view(&self.world, 1.0, 1.5)
    }

    /// The name and the variant of the picture in the hand.
    fn hand_picture(&self) -> String {
        let item = self.hand().item;
        item.map_or_else(String::new, |item| {
            format!("{} {}", item.identifier, item.metadata)
        })
    }

    fn is_using(&self) -> bool {
        self.world.interactions.item_use.is_using()
    }

    /// How many items the slot in the player's hand shows.
    fn held_count(&self) -> u16 {
        let held = self.world.items.held_view();
        held.map_or(0, |view| view.count)
    }
}

/// Item facts that know bread.
fn foods() -> RuntimeEquipmentCatalog {
    let bread = CompiledItemUseOverlay {
        identifier: BREAD.into(),
        duration_ticks: Some(MEAL),
        food_can_always_eat: Some(false),
        use_modifiers_present: true,
        movement_modifier_bits: Some(0.33_f64.to_bits()),
        ..Default::default()
    };
    let facts = EquipmentItemFacts {
        item_use_overlays: &[bread],
        ..Default::default()
    };
    let file = encode_equipment_catalog_with_use_profiles([1; 32], [1; 32], &[], &[], facts);
    RuntimeEquipmentCatalog::decode(&file.unwrap()).unwrap()
}

/// What the tests read of a packet.
#[derive(Debug, PartialEq)]
enum Sent {
    UseInAir,
    UseOnBlock { position: [i32; 3], works: bool },
    StopUsing,
    Hit(u64),
    Swing,
    Respawn,
    GetUp,
}

impl Sent {
    fn read(packet: &Packet) -> Option<Self> {
        if swing(packet).is_some() {
            return Some(Self::Swing);
        }
        if *packet == protocol::respawn_request_packet(PLAYER) {
            return Some(Self::Respawn);
        }
        if *packet == protocol::stop_sleeping_packet(PLAYER) {
            return Some(Self::GetUp);
        }
        match observe_transaction(packet)?.body {
            TransactionBody::ItemUse(used) => match used.action {
                ItemUseAction::ClickAir => Some(Self::UseInAir),
                ItemUseAction::ClickBlock => Some(Self::UseOnBlock {
                    position: used.position,
                    works: used.predicted_success,
                }),
                _ => None,
            },
            TransactionBody::ItemUseOnActor(used) => {
                (used.action == Some(ActorUseAction::Attack)).then_some(Self::Hit(used.runtime_id))
            }
            TransactionBody::Release(_) => Some(Self::StopUsing),
            TransactionBody::Normal | TransactionBody::Mismatch => None,
        }
    }
}

#[test]
fn a_hungry_player_eats_while_the_button_is_down() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.set_hunger(10.0);
    play.face(UP);

    play.press(Action::Use);
    let started = play.tick(1);
    assert_eq!(started, [Sent::UseInAir]);
    assert!(play.is_using());
    assert_eq!(play.tick(MEAL - 2), []);
    // The server takes the bread at the second use, which ends the meal.
    assert_eq!(play.tick(3), [Sent::UseInAir]);
}

#[test]
fn letting_go_of_the_button_stops_a_meal() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.set_hunger(10.0);
    play.face(UP);

    play.press(Action::Use);
    play.tick(MEAL / 2);
    play.release(Action::Use);
    assert!(play.tick(1).contains(&Sent::StopUsing));
    assert!(!play.is_using());
    play.tick(MEAL);
    assert_eq!(play.held_count(), 3);
}

#[test]
fn a_full_player_drinks_a_potion_but_eats_no_bread() {
    for (item, works) in [(BREAD, false), ("minecraft:potion", true)] {
        let mut play = Play::new(PlayerGameMode::Survival);
        play.give(&[(item, 1)]);
        play.set_hunger(20.0);
        play.face(UP);
        play.press(Action::Use);
        play.tick(2);
        assert_eq!(play.is_using(), works, "{item}");
    }
}

#[test]
fn each_press_throws_one_snowball() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[("minecraft:snowball", 16)]);
    play.face(UP);
    for left in [15, 14] {
        let sent = play.tap(Action::Use);
        let uses = sent.iter().filter(|sent| **sent == Sent::UseInAir);
        assert_eq!(uses.count(), 1, "{sent:?}");
        assert!(sent.contains(&Sent::Swing), "{sent:?}");
        assert_eq!(play.held_count(), left);
        play.tick(10);
    }
}

#[test]
fn a_press_puts_armor_on() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[("minecraft:iron_helmet", 1)]);
    play.face(UP);
    play.tap(Action::Use);
    assert_eq!(play.held_count(), 0);
    let ledger = play.world.items.player.inventory.ledger();
    let worn = ledger.gear_slot_state(InventoryTarget::Armor(0));
    assert!(matches!(worn, Some(PlayerInventorySlot::Present(stack)) if !stack.is_empty()));
}

#[test]
fn a_chest_in_view_opens_and_the_food_in_hand_stays() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.set_hunger(10.0);
    let chest = [8, 2, 10];
    play.set_block(chest, "minecraft:chest");
    play.face(SOUTH);

    play.press(Action::Use);
    let sent = play.tick(2);
    let opened =
        |sent: &Sent| matches!(sent, Sent::UseOnBlock { position, .. } if *position == chest);
    assert!(sent.iter().any(opened), "{sent:?}");
    assert!(!sent.contains(&Sent::UseInAir), "{sent:?}");
    assert!(!play.is_using());
}

#[test]
fn a_block_can_be_placed_right_after_hitting_someone() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[("minecraft:stone", 2)]);
    play.spawn_someone();
    play.face(SOMEONE_IN_VIEW);
    let sent = play.tap(Action::Attack);
    assert!(sent.contains(&Sent::Hit(SOMEONE)), "{sent:?}");

    play.face(WEST_FLOOR);
    let sent = play.tap(Action::Use);
    let placed = |sent: &Sent| matches!(sent, Sent::UseOnBlock { works: true, .. });
    assert!(sent.iter().any(placed), "{sent:?}");
}

#[test]
fn a_hit_holds_off_the_use_of_an_item_for_a_moment() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[("minecraft:snowball", 16)]);
    play.spawn_someone();
    play.face(SOMEONE_IN_VIEW);
    play.tap(Action::Attack);
    play.face(UP);
    let sent = play.tap(Action::Use);
    assert!(!sent.contains(&Sent::UseInAir), "{sent:?}");
    play.tick(4);
    let sent = play.tap(Action::Use);
    assert!(sent.contains(&Sent::UseInAir), "{sent:?}");
}

#[test]
fn dying_ends_a_meal() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.set_hunger(10.0);
    play.face(UP);
    play.press(Action::Use);
    play.tick(2);
    assert!(play.is_using());
    play.die();
    assert!(!play.is_using());
}

/// What the player carried lies where they died, so they must learn of their death.
#[test]
fn the_dead_come_back_when_they_ask_to() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.die();
    assert_eq!(play.tick(60), []);
    play.world.toggle_inventory();
    assert!(!play.world.items.screen_open(), "the dead carry nothing");

    play.choose(&[MenuEvent::Confirm]);
    assert_eq!(play.tick(1), [Sent::Respawn]);
    assert_eq!(play.tick(20), [], "the server gets time to answer");
    assert_eq!(play.tick(20), [Sent::Respawn]);

    play.come_back();
    assert!(play.world.death.is_none());
    assert_eq!(play.tick(60), []);
}

#[test]
fn a_world_can_bring_the_dead_back_at_once() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.world.items.ui.apply_death_rules(DeathRules {
        immediate_respawn: Some(true),
        ..Default::default()
    });
    play.die();
    assert_eq!(play.tick(1), [Sent::Respawn]);
}

#[test]
fn night_vision_acts_until_the_server_ends_it() {
    let mut play = Play::new(PlayerGameMode::Survival);
    for (action, acts) in [
        (ActorEffectAction::Add, true),
        (ActorEffectAction::Remove, false),
    ] {
        assert_ne!(play.world.items.has_effect(Effect::NightVision), acts);
        play.change_effect(Effect::NightVision, action);
        assert_eq!(play.world.items.has_effect(Effect::NightVision), acts);
    }
}

/// The sky, the fog and the light follow from this.
#[test]
fn the_eye_knows_its_place() {
    let Some(dir) = local_assets() else { return };
    let blocks = std::fs::read(dir.join(carriers::WORLD.output)).unwrap();
    let blocks = RuntimeAssets::decode(&blocks).unwrap();
    let mut play = Play::with(PlayerGameMode::Creative, blocks);
    let eye = play.world.current_eye();
    let place = |play: &Play| play.world.place(eye, 1.0, Storm::default());
    let outside = Place {
        dimension: OVERWORLD_DIMENSION_ID,
        medium: CameraMedium::Air,
        brightness: 1.0,
        fire_resistant: false,
        time_ticks: play.world.world_time_ticks,
        storm: Storm::default(),
    };
    assert_eq!(place(&play), outside);
    for (block, medium) in [
        ("minecraft:water", CameraMedium::Water),
        ("minecraft:lava", CameraMedium::Lava),
    ] {
        play.set_block(EYE.map(|along| along.floor() as i32), block);
        assert_eq!(place(&play), Place { medium, ..outside });
    }
    play.change_effect(Effect::FireResistance, ActorEffectAction::Add);
    assert!(place(&play).fire_resistant);
    play.receive(WorldEvent::ChangeDimension(ChangeDimensionEvent {
        dimension: NETHER_DIMENSION_ID,
        position: EYE,
        respawn: false,
        loading_screen_id: None,
    }));
    assert_eq!(place(&play).dimension, NETHER_DIMENSION_ID);
}

#[test]
fn the_arm_swings_all_the_way_while_mining() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.face(WEST_FLOOR);
    play.press(Action::Attack);
    let mut swings = Vec::new();
    for _ in 0..12 {
        play.tick(1);
        swings.push(play.world.interactions.swing_progress(1.0));
    }
    let farthest = swings.iter().copied().fold(0.0, f32::max);
    assert!(farthest > 0.5, "{swings:?}");
    let starts = swings.windows(2).filter(|pair| pair[1] < pair[0]);
    assert!((1..=3).contains(&starts.count()), "{swings:?}");
}

#[test]
fn a_bow_shows_how_far_it_is_drawn() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[("minecraft:bow", 1), ("minecraft:arrow", 5)]);
    play.face(UP);
    play.tick(10);
    play.press(Action::Use);
    let mut pictures = vec![play.hand_picture()];
    for _ in 0..30 {
        play.tick(1);
        pictures.push(play.hand_picture());
    }
    pictures.dedup();
    assert_eq!(
        pictures,
        [
            "minecraft:bow 0",
            "minecraft:bow_pulling 0",
            "minecraft:bow_pulling 1",
            "minecraft:bow_pulling 2"
        ]
    );
    play.release(Action::Use);
    play.tick(1);
    assert_eq!(play.hand_picture(), "minecraft:bow 0");
}

#[test]
fn the_hand_sinks_before_it_shows_another_item() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 1), ("minecraft:stick", 1)]);
    play.tick(10);
    assert_eq!(play.hand().pose.equip, 1.0);
    assert_eq!(play.hand_picture(), "minecraft:bread 0");

    play.press(Action::Hotbar2);
    play.world.handle_hotbar_input(&play.actions, 0, &play.net);
    play.tick(1);
    assert!(play.hand().pose.equip < 1.0);
    assert_eq!(play.hand_picture(), "minecraft:bread 0");
    play.tick(10);
    assert_eq!(play.hand().pose.equip, 1.0);
    assert_eq!(play.hand_picture(), "minecraft:stick 0");
}

#[test]
fn bread_goes_to_the_mouth_while_the_player_eats() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.set_hunger(10.0);
    play.face(UP);
    assert_eq!(play.hand().pose.consume, None);
    play.press(Action::Use);
    play.tick(MEAL / 2);
    let Some((eaten, all)) = play.hand().pose.consume else {
        panic!("the bread stays down");
    };
    assert_eq!(all, MEAL as f32);
    assert!((1.0..all).contains(&eaten), "{eaten}");
    play.release(Action::Use);
    play.tick(1);
    assert_eq!(play.hand().pose.consume, None);
}

#[test]
fn a_sign_opens_when_the_server_asks_and_goes_back_with_its_text() {
    let mut play = Play::new(PlayerGameMode::Creative);
    let position = [8, 1, 10];
    play.set_block(position, "minecraft:birch_standing_sign");
    play.world.toggle_inventory();
    play.ask_for_sign(position);
    let world = &mut play.world;
    assert!(
        !world.items.ui.sign_editor().is_open(),
        "one screen at a time"
    );
    world.toggle_inventory();
    world.follow_sign(&play.net);
    let edit = world.items.ui.sign_editor_mut().active_mut().unwrap();
    assert_eq!(edit.look().texture, "textures/ui/sign_birch");
    for letter in "Moi".chars() {
        assert!(edit.insert(letter, |_| true));
    }
    assert!(play.sent_signs().is_empty(), "the player still writes");
    assert!(play.world.items.screen_open());

    // Escape closes whatever screen is open.
    play.world.toggle_inventory();
    let [(at, record)] = &play.sent_signs()[..] else {
        panic!("the sign goes back once");
    };
    assert!(!play.world.items.screen_open());
    assert_eq!(*at, position);
    let record = BlockEntityNbt::decode_prefix(record).unwrap().0;
    let record = record.parse().unwrap();
    let front = record.compound("FrontText").unwrap();
    assert_eq!(front.string("Text"), Some("Moi"));
}

/// The bundled server ends the session over a sign that is eight blocks away or that a dead player
/// wrote on. Water can carry off someone who writes.
#[test]
fn a_sign_closes_before_the_server_refuses_it() {
    for (z, stays_open, goes_back) in [(2, true, 0), (1, false, 1), (0, false, 0)] {
        let mut play = Play::new(PlayerGameMode::Survival);
        play.ask_for_sign([8, 1, z]);
        assert!(play.world.items.screen_open());
        assert_eq!(play.sent_signs().len(), goes_back, "at z = {z}");
        assert_eq!(play.world.items.screen_open(), stays_open, "at z = {z}");
    }
    let mut play = Play::new(PlayerGameMode::Survival);
    play.ask_for_sign([8, 1, 10]);
    let death = CommittedControlEvent::LocalDeath { sequence: 1_000 };
    play.world.apply_control(death, &play.net);
    assert_eq!(play.sent_signs(), []);
    assert!(!play.world.items.screen_open());
}

/// Land that stays in memory for good fills a console within minutes of flying.
#[test]
fn travellers_leave_the_land_behind_them() {
    let mut play = Play::new(PlayerGameMode::Creative);
    let start = [8, 0, 8];
    play.tap(Action::Jump);
    play.tap(Action::Jump);
    play.face(EAST);
    play.press(Action::Sprint);
    play.walk(true);
    let mut newest = 0;
    let mut fly_to = |column: i32| {
        // The server sends the land as it comes into view.
        for _ in 0..200 {
            let [x, _, _] = play.world.curr_eye.to_array();
            let here = (x / 16.0) as i32;
            if here == column {
                break;
            }
            for next in newest + 1..=here + 2 {
                play.receive(column_of_air(&play.world.stream, [next, 0]));
                newest = next;
            }
            play.tick(1);
        }
        let here = play.world.curr_eye.to_array().map(|axis| axis as i32);
        assert_eq!(here[0] / 16, column);
        assert!(play.world.block_at(here).is_some());
        play.world.block_at(start)
    };
    assert!(fly_to(2).is_some(), "the start is still in view");
    assert_eq!(fly_to(7), None);
}

#[test]
fn sleepers_see_the_foot_of_their_bed_until_they_get_up() {
    let mut play = Play::new(PlayerGameMode::Survival);
    let pillow = [9, 1, 9];
    // Its foot is in the west.
    play.set_block(pillow, "minecraft:bed");
    play.sleep(None);
    assert_eq!(play.world.view_from_bed(), None);

    play.sleep(Some(pillow));
    let (eye, rotation) = play.world.view_from_bed().unwrap();
    assert!(eye.distance(Vec3::new(9.5, 1.7625, 9.5)) < 0.001, "{eye}");
    assert_eq!(rotation, [0.0, 90.0]);
    assert!(play.world.items.screen_open());
    assert_eq!(play.tick(1), []);

    play.world.toggle_inventory();
    play.world.follow_sleep(&play.net);
    play.world.follow_sleep(&play.net);
    assert_eq!(play.tick(1), [Sent::GetUp]);
    assert!(play.world.view_from_bed().is_some(), "the server decides");

    play.sleep(None);
    assert_eq!(play.world.view_from_bed(), None);
    assert!(!play.world.items.screen_open());
}

#[test]
fn messages_of_the_server_arrive_translated() {
    let mut play = Play::new(PlayerGameMode::Survival);
    let words = [
        ("multiplayer.player.joined", "%s joined the game"),
        ("record.nowPlaying", "Now playing: %s"),
        ("tile.bed.noSleep", "You can only sleep at night"),
    ];
    let words = words.map(|(key, value)| LangEntry {
        key: key.into(),
        value: value.into(),
    });
    let file = assets::encode_lang_catalog([1; 32], [1; 32], &words).unwrap();
    let words = RuntimeLangCatalog::decode(&file).unwrap();
    let items = &mut play.world.items;
    items.ui.set_lang_catalog(Arc::new(words));
    let now = Instant::now();
    let told = [
        (TextKind::Translation, "§7%tile.bed.noSleep§r", None),
        (
            TextKind::Translation,
            "%multiplayer.player.joined",
            Some("Kim"),
        ),
        (TextKind::JukeboxPopup, "%record.nowPlaying", Some("C418")),
        (TextKind::System, "100%", None),
    ];
    for (sequence, (kind, message, parameter)) in (1_000..).zip(told) {
        let event = UiEvent::Text(TextEvent {
            category: TextCategory::MessageOnly,
            kind,
            needs_translation: kind != TextKind::System,
            source: None,
            message: message.into(),
            parameters: parameter.into_iter().map(Arc::from).collect(),
            xuid: "".into(),
            platform_chat_id: "".into(),
            filtered_message: None,
        });
        items.commit_ui_event(CommittedUiEvent::Ui { sequence, event }, now);
    }
    let feed: Vec<_> = items.chat_lines.iter().map(|(line, _)| line).collect();
    let wanted = ["You can only sleep at night", "Kim joined the game", "100%"];
    assert_eq!(feed, wanted);
    let (banner, _) = items.action_bar.as_ref().unwrap();
    assert_eq!(banner, "Now playing: C418");

    // What a command of the Game Menu did, which the menu shows itself.
    let rows = items.ui.chat().messages().len();
    let event = UiEvent::CommandOutput(CommandOutputEvent {
        output_type: "alloutput".into(),
        success_count: 1,
        messages: [CommandOutputMessage {
            message_id: "commands.time.set".into(),
            success: true,
            parameters: [].into(),
        }]
        .into(),
        data: None,
    });
    let sequence = 2_000;
    items.commit_ui_event(CommittedUiEvent::Ui { sequence, event }, now);
    assert_eq!(items.ui.chat().messages().len(), rows);
}
