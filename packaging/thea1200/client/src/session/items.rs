//! Player inventory, hotbar selection, survival HUD vitals and chat feed for THEA1200.

use anyhow::{Result, bail};
use assets::facts::ItemFacts;
use chunk_pipeline::WorldStream;
use client_session::{NetworkHandle, PacketSendError};
use client_ui::ui_runtime::{
    SequencedLocalAttributes, SequencedUiEvent, UiApplyOutcome, UiRuntime, flush_inventory_send,
};
use client_world::{CommittedUiEvent, WorldAuthority};
use inventory::inventory_ledger::InventoryTarget;
use player_state::PlayerState;
use protocol::{HOTBAR_SLOT_COUNT, InventoryEvent, PlayerGameMode, TextKind, TitleAction, UiEvent};
use protocol_ids::Effect;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use ui::{HudStore, TimedText};
use ui_screens::text::resolve_chat_line;

const MAX_CHAT_LINES: usize = 6;
const CHAT_TTL: Duration = Duration::from_secs(10);
const ACTION_BAR_TTL: Duration = Duration::from_secs(3);

/// What the HUD shows of one hotbar slot.
#[derive(Clone, Debug)]
pub struct HotbarSlotView {
    pub identifier: String,
    pub metadata: u32,
    pub count: u16,
}

/// Authoritative local player inventory, hotbar, vitals and recent chat text.
pub struct PlayerItems {
    pub player: PlayerState,
    /// Vitals, and the state of the inventory and container screens.
    pub ui: UiRuntime,
    started: Instant,
    pub armor: f32,
    pub chat_lines: VecDeque<(String, Instant)>,
    pub action_bar: Option<(String, Instant)>,
    pub selected_label: Option<(String, Instant)>,
    /// The slot, item and variant `selected_label` last named.
    labelled: Option<(u8, i32, u32)>,
}

impl PlayerItems {
    pub fn new(mut player: PlayerState, now: Instant) -> Self {
        player.inventory_commands().use_builtin_fuels();
        Self {
            ui: UiRuntime::new(player.inventory.session_id()),
            player,
            started: now,
            armor: 0.0,
            chat_lines: VecDeque::new(),
            action_bar: None,
            selected_label: None,
            labelled: None,
        }
    }

    /// The screens' clock at `now`.
    pub fn ui_millis(&self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.started);
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    }

    pub fn game_mode(&self) -> Option<PlayerGameMode> {
        self.player.facts.player_game_mode()
    }

    pub fn is_creative(&self) -> bool {
        self.game_mode() == Some(PlayerGameMode::Creative)
    }

    /// Whether `effect`, say of a potion, acts on the player.
    pub fn has_effect(&self, effect: Effect) -> bool {
        let effects = self.ui.gameplay_hud().effects();
        effects
            .iter()
            .any(|active| active.effect_id == effect.wire_value())
    }

    pub fn selected_slot(&self) -> u8 {
        self.player
            .selected_hotbar_slot()
            .unwrap_or(0)
            .min(HOTBAR_SLOT_COUNT - 1)
    }

    /// Reads the 9 hotbar slots for HUD rendering.
    pub fn hotbar_views(&self) -> [Option<HotbarSlotView>; 9] {
        let ledger = self.player.inventory.ledger();
        std::array::from_fn(|slot| {
            let stack = ledger.target_stack(InventoryTarget::Player(slot as u8))?;
            if stack.count == 0 || stack.network_id == 0 {
                return None;
            }
            let identifier = ledger
                .negotiated_item_entry(stack.network_id)
                .map(|entry| entry.identifier.to_string())
                .unwrap_or_else(|| format!("item:{}", stack.network_id));
            Some(HotbarSlotView {
                identifier,
                metadata: stack.metadata,
                count: stack.count,
            })
        })
    }

    /// Returns the currently held item view, if any.
    pub fn held_view(&self) -> Option<HotbarSlotView> {
        let slot = usize::from(self.selected_slot());
        self.hotbar_views().get(slot).cloned().flatten()
    }

    /// Selects a 0-based hotbar slot (`0..=8`) and queues its equipment packet.
    pub fn select_slot(&mut self, slot: u8, net: &NetworkHandle<usize>) {
        let target = slot.min(HOTBAR_SLOT_COUNT - 1);
        if self.player.selected_hotbar_slot() == Some(target) {
            return;
        }
        let mode = self.player.facts.player_game_mode();
        let session = &mut self.player.inventory;
        if let Ok(packet) = session.hotbar_packet(target) {
            let ready = packet.is_some();
            if let Some(packet) = packet {
                let _ = net.send_hotbar_packet(packet);
            }
            session.queue_local_hotbar_selection(target, mode);
            if ready {
                session.clear_pending_hotbar_selection(target);
            }
        }
    }

    /// Steps the selected hotbar slot by `delta` (wrapping cleanly around 0..9).
    pub fn cycle_slot(&mut self, delta: i32, net: &NetworkHandle<usize>) {
        if delta == 0 {
            return;
        }
        let slots = i32::from(HOTBAR_SLOT_COUNT);
        let current = i32::from(self.selected_slot());
        let next = ((current + delta).rem_euclid(slots)) as u8;
        self.select_slot(next, net);
    }

    /// Names the held item above the hotbar whenever it changes.
    fn refresh_selected_label(&mut self, now: Instant) {
        let held = self.player.selected_stack().map(|stack| {
            let slot = self.selected_slot();
            (slot, stack.network_id, stack.metadata)
        });
        if held == self.labelled {
            return;
        }
        self.labelled = held;
        self.selected_label = self.held_view().map(|held| {
            let name = match self.player.selected_stack_custom_name() {
                Some(name) => name.to_string(),
                None => self.ui.default_item_name(&held.identifier, held.metadata),
            };
            (strip_formatting(&name), now)
        });
    }

    /// Whether the inventory, a container or a sign is open, or the player lies in bed.
    pub fn screen_open(&self) -> bool {
        let ui = &self.ui;
        ui.inventory_open() || ui.sign_editor().is_open() || ui.local_sleeping()
    }

    /// Whether the open screen takes what the keyboard types.
    pub fn typing(&self) -> bool {
        self.ui.sign_editor().is_open() || self.ui.screen_state().text_focused()
    }

    /// Closes a screen that cannot be shown, and says so. A bed works without its screen.
    pub fn refuse_screen(&mut self, reason: String, now: Instant) {
        if self.ui.local_sleeping() {
            return;
        }
        self.ui.close_inventory(&mut self.player);
        self.ui.sign_editor_mut().request_finish();
        self.action_bar = Some((reason, now));
    }

    /// Drops one item (or the whole stack when `whole_stack` is true) from the active hotbar slot.
    pub fn throw_selected(&mut self, whole_stack: bool) -> bool {
        let Some(slot) = self.player.selected_hotbar_slot() else {
            return false;
        };
        let amount = if whole_stack { None } else { Some(1) };
        self.player
            .inventory_commands()
            .begin_world_drop(slot, amount)
            .is_ok()
    }

    /// Flushes queued inventory and held-equipment packets to the server.
    pub fn flush(&mut self, net: &NetworkHandle<usize>, now_millis: u64) -> Result<()> {
        let mode = self.player.facts.player_game_mode();
        match flush_inventory_send(&mut self.player, &mut self.ui, now_millis, |packet| {
            net.send_inventory_packet(packet)
        }) {
            Ok(_) | Err(PacketSendError::Full(_)) => {}
            Err(error) => bail!("inventory send failed: {error:?}"),
        }
        while let Some(packet) = self.ui.take_client_packet() {
            match net.send_inventory_packet(packet) {
                Ok(()) => {}
                Err(PacketSendError::Full(packet)) => {
                    self.ui.requeue_client_packet(packet);
                    break;
                }
                Err(error) => bail!("screen send failed: {error:?}"),
            }
        }
        let session = &mut self.player.inventory;
        if let Ok(Some((slot, packet))) = session.changed_held_equipment_packet(mode) {
            match net.send_hotbar_packet(packet) {
                Ok(()) => {
                    let _ = session.clear_pending_hotbar_selection(slot);
                }
                Err(PacketSendError::Full(_)) => {}
                Err(error) => bail!("hotbar send failed: {error:?}"),
            }
        }
        if let Ok(Some(packet)) = session.changed_offhand_equipment_packet() {
            match net.send_hotbar_packet(packet) {
                Ok(()) => session.acknowledge_offhand_equipment(),
                Err(PacketSendError::Full(_)) => {}
                Err(error) => bail!("offhand send failed: {error:?}"),
            }
        }
        Ok(())
    }

    /// Feeds incoming inventory, item-registry and local-equipment packets directly to `PlayerState`.
    pub fn ingest_inventory_event(
        &mut self,
        sequence: u64,
        authority: &WorldAuthority,
        event: InventoryEvent,
    ) {
        let event = match authority.block_network_id(authority.air_block_id()) {
            Some(air) => event.without_air_blocks(air),
            None => event,
        };
        let session = self.ui.session_id();
        if self
            .ui
            .enqueue_inventory_event(&mut self.player, session, sequence, event)
            .is_ok()
        {
            self.ui.drain_pending_inventory(&mut self.player);
        }
        self.recompute_armor();
    }

    /// Lets recipes take effect once the world has committed everything before them.
    pub fn follow_stream(&mut self, stream: &WorldStream) {
        let committed = (
            stream.biome_tint_identity().stream(),
            stream.form_dimension_epoch(),
            stream.inventory_committed_through(),
        );
        let session = self.ui.session_id();
        self.ui
            .synchronize_crafting_frontier(&mut self.player, session, Some(committed));
        self.ui.drain_pending_inventory(&mut self.player);
    }

    pub fn ingest_item_registry(&mut self, sequence: u64, registry: protocol::ItemRegistryEvent) {
        let session = self.ui.session_id();
        if self
            .ui
            .enqueue_item_registry_event(&mut self.player, session, sequence, registry)
            .is_ok()
        {
            self.ui.drain_pending_inventory(&mut self.player);
        }
    }

    pub fn ingest_local_equipment(&mut self, sequence: u64, event: protocol::EquipmentEvent) {
        if Some(event.actor_runtime_id) == self.player.inventory.local_runtime_id() {
            self.player
                .inventory
                .retain_local_selected_equipment(sequence, event);
        }
    }

    /// Applies one committed UI/player-facts event drained from `WorldStream`.
    pub fn commit_ui_event(&mut self, event: CommittedUiEvent, now: Instant) {
        let session = self.ui.session_id();
        let local_millis = self.ui_millis(now);
        let attributes = |fifo_sequence, server_tick, attributes| SequencedLocalAttributes {
            session_id: session,
            fifo_sequence,
            local_millis,
            server_tick,
            attributes,
        };
        // The shared state skips and counts what it cannot use.
        let _ = match event {
            CommittedUiEvent::LocalAbilities {
                sequence,
                stream_identity,
                event,
            } => {
                self.player
                    .facts
                    .apply_local_abilities(session, stream_identity, sequence, event);
                Ok(())
            }
            // Only the Game Menu gives commands, and it shows what they did.
            CommittedUiEvent::Ui {
                event: UiEvent::CommandOutput(_),
                ..
            } => Ok(()),
            CommittedUiEvent::Ui { sequence, event } => {
                let place = TextPlace::of(&event);
                let envelope = SequencedUiEvent {
                    session_id: session,
                    fifo_sequence: sequence,
                    local_millis,
                    server_tick: None,
                    event,
                };
                let outcome = self.ui.apply(&mut self.player, envelope);
                if let (Some(place), Ok(UiApplyOutcome::Applied)) = (place, &outcome) {
                    self.show_text(place, now);
                }
                outcome.map(|_| ())
            }
            CommittedUiEvent::LocalAttributes {
                sequence,
                server_tick,
                attributes: changed,
            } => self.ui.apply_local_attributes(
                &mut self.player,
                attributes(sequence, server_tick, changed),
            ),
            CommittedUiEvent::LocalSpawn {
                sequence,
                health,
                ridden_unique_id,
            } => self.ui.apply_local_spawn(
                &mut self.player,
                attributes(sequence, 0, health),
                ridden_unique_id,
            ),
            CommittedUiEvent::LocalMetadata {
                sequence, metadata, ..
            } => self
                .ui
                .apply_local_metadata(session, sequence, metadata.as_ref()),
            CommittedUiEvent::LocalEffect { sequence, event } => {
                self.ui
                    .apply_local_effect(session, sequence, event, local_millis)
            }
            _ => Ok(()),
        };
    }

    /// Shows the text that the shared UI has just translated and put in `place`.
    fn show_text(&mut self, place: TextPlace, now: Instant) {
        let text = match place {
            TextPlace::Chat => {
                let words = self.ui.translator();
                let row = self.ui.chat().messages().back();
                row.map(|row| strip_formatting(&resolve_chat_line(row, |key| words.lookup(key))))
            }
            TextPlace::Banner(of) => of(self.ui.hud()).map(|shown| strip_formatting(&shown.text)),
        };
        // A banner has a line for a title, which stays empty.
        let text = text.as_deref().map_or("", str::trim).to_owned();
        if text.is_empty() {
            return;
        }
        match place {
            TextPlace::Chat => self.push_chat(text, now),
            TextPlace::Banner(_) => self.action_bar = Some((text, now)),
        }
    }

    pub fn push_chat(&mut self, line: String, now: Instant) {
        if self.chat_lines.len() >= MAX_CHAT_LINES {
            self.chat_lines.pop_front();
        }
        self.chat_lines.push_back((line, now));
    }

    pub fn prune_transient(&mut self, now: Instant) {
        self.refresh_selected_label(now);
        while let Some((_, at)) = self.chat_lines.front() {
            if now.saturating_duration_since(*at) > CHAT_TTL {
                self.chat_lines.pop_front();
            } else {
                break;
            }
        }
        if let Some((_, at)) = &self.action_bar
            && now.saturating_duration_since(*at) > ACTION_BAR_TTL
        {
            self.action_bar = None;
        }
        if let Some((_, at)) = &self.selected_label
            && now.saturating_duration_since(*at) > ACTION_BAR_TTL
        {
            self.selected_label = None;
        }
    }

    fn recompute_armor(&mut self) {
        let ledger = self.player.inventory.ledger();
        let facts = ItemFacts::builtin().ok();
        let mut points = 0.0f32;
        for slot in 0..protocol::ARMOR_SLOTS {
            let Some(stack) = ledger.target_stack(InventoryTarget::Armor(slot)) else {
                continue;
            };
            if stack.count == 0 {
                continue;
            }
            let Some(name) = ledger
                .negotiated_item_entry(stack.network_id)
                .map(|e| e.identifier.as_ref())
            else {
                continue;
            };
            let defense = facts
                .and_then(|table| table.by_identifier(name))
                .and_then(|fact| fact.equipment_protection(name))
                .unwrap_or(0);
            points += defense as f32;
        }
        self.armor = points.min(20.0);
    }
}

/// Where the shared UI keeps a text of the server.
#[derive(Clone, Copy)]
enum TextPlace {
    Chat,
    /// Above the hotbar.
    Banner(fn(&HudStore) -> Option<&TimedText>),
}

impl TextPlace {
    fn of(event: &UiEvent) -> Option<Self> {
        let kind = match event {
            UiEvent::Text(text) => text.kind,
            UiEvent::RawText(raw) => raw.text.kind,
            UiEvent::Title(title) => {
                let bars = [TitleAction::ActionBar, TitleAction::ActionBarJson];
                let bar = Self::Banner(HudStore::actionbar_request);
                return bars.contains(&title.action).then_some(bar);
            }
            _ => return None,
        };
        Some(match kind {
            TextKind::Tip => Self::Banner(HudStore::tip_request),
            TextKind::Popup => Self::Banner(HudStore::popup_request),
            TextKind::JukeboxPopup => Self::Banner(HudStore::jukebox_popup_request),
            _ => Self::Chat,
        })
    }
}

fn strip_formatting(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch == '§' {
            let _ = chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}
