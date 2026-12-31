//! Player inventory, hotbar selection, survival HUD vitals and chat feed for THEA1200.

use crate::menu::PaletteEntry;
use anyhow::{Result, bail};
use assets::facts::ItemFacts;
use client_session::{NetworkHandle, PacketSendError};
use client_world::{CommittedUiEvent, LocalPlayerStat, WorldAuthority};
use inventory::inventory_ledger::{CreativeDestination, InventoryTarget};
use player_state::PlayerState;
use protocol::{
    ActorAttribute, ActorMetadata, ActorMetadataValue, HOTBAR_SLOT_COUNT, HudEvent, InventoryEvent,
    PlayerGameMode, TextKind, TitleAction, UiEvent,
};
use protocol_ids::{ActorDataKey, Attribute};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

const DEFAULT_MAX_HEALTH: f32 = 20.0;
const DEFAULT_MAX_HUNGER: f32 = 20.0;
const MAX_CHAT_LINES: usize = 6;
const CHAT_TTL: Duration = Duration::from_secs(10);
const ACTION_BAR_TTL: Duration = Duration::from_secs(3);

/// Display snapshot of one hotbar slot for HUD and held-item rendering.
#[derive(Clone, Debug)]
pub struct HotbarSlotView {
    pub identifier: String,
    pub metadata: u32,
    pub count: u16,
    pub block_runtime_id: i32,
}

/// Authoritative local player inventory, hotbar, vitals and recent chat text.
pub struct PlayerItems {
    pub player: PlayerState,
    pub health: [f32; 2],
    pub hunger: [f32; 2],
    pub armor: f32,
    pub air_supply: [i16; 2],
    pub xp_level: i32,
    pub xp_progress: f32,
    pub chat_lines: VecDeque<(String, Instant)>,
    pub action_bar: Option<(String, Instant)>,
    pub selected_label: Option<(String, Instant)>,
}

impl PlayerItems {
    pub fn new(player: PlayerState) -> Self {
        Self {
            player,
            health: [DEFAULT_MAX_HEALTH, DEFAULT_MAX_HEALTH],
            hunger: [DEFAULT_MAX_HUNGER, DEFAULT_MAX_HUNGER],
            armor: 0.0,
            air_supply: [300, 300],
            xp_level: 0,
            xp_progress: 0.0,
            chat_lines: VecDeque::new(),
            action_bar: None,
            selected_label: None,
        }
    }

    pub fn game_mode(&self) -> Option<PlayerGameMode> {
        self.player.facts.player_game_mode()
    }

    pub fn is_creative(&self) -> bool {
        self.game_mode() == Some(PlayerGameMode::Creative)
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
                block_runtime_id: stack.block_runtime_id,
            })
        })
    }

    /// Returns the currently held item view, if any.
    pub fn held_view(&self) -> Option<HotbarSlotView> {
        let slot = usize::from(self.selected_slot());
        self.hotbar_views().get(slot).cloned().flatten()
    }

    /// Selects a 0-based hotbar slot (`0..=8`) and queues its equipment packet.
    pub fn select_slot(&mut self, slot: u8, net: &NetworkHandle<usize>, now: Instant) {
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
        if let Some(held) = self.held_view() {
            self.selected_label = Some((pretty_item_name(&held.identifier), now));
        }
    }

    /// Steps the selected hotbar slot by `delta` (wrapping cleanly around 0..9).
    pub fn cycle_slot(&mut self, delta: i32, net: &NetworkHandle<usize>, now: Instant) {
        if delta == 0 {
            return;
        }
        let slots = i32::from(HOTBAR_SLOT_COUNT);
        let current = i32::from(self.selected_slot());
        let next = ((current + delta).rem_euclid(slots)) as u8;
        self.select_slot(next, net, now);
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
        let session = &mut self.player.inventory;
        match session.flush_inventory_send(now_millis, |packet| net.send_inventory_packet(packet)) {
            Ok(_) | Err(PacketSendError::Full(_)) => {}
            Err(error) => bail!("inventory send failed: {error:?}"),
        }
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
        let session = self.player.inventory.session_id();
        if self
            .player
            .inventory
            .enqueue_inventory_event(session, sequence, event)
            .is_ok()
        {
            self.player.inventory.drain_pending_inventory();
        }
        self.recompute_armor();
    }

    pub fn ingest_item_registry(&mut self, sequence: u64, registry: protocol::ItemRegistryEvent) {
        let session = self.player.inventory.session_id();
        if self
            .player
            .inventory
            .enqueue_item_registry_event(session, sequence, registry)
            .is_ok()
        {
            self.player.inventory.drain_pending_inventory();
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
    pub fn commit_ui_event(&mut self, session: u64, event: CommittedUiEvent, now: Instant) {
        match event {
            CommittedUiEvent::LocalAbilities {
                sequence,
                stream_identity,
                event,
            } => {
                self.player
                    .facts
                    .apply_local_abilities(session, stream_identity, sequence, event);
            }
            CommittedUiEvent::Ui {
                event: UiEvent::GameMode(event),
                ..
            } => {
                self.player.facts.apply_game_mode_update(event.update);
            }
            CommittedUiEvent::Ui {
                event: UiEvent::DefaultGameMode(event),
                ..
            } => {
                self.player
                    .facts
                    .apply_default_game_mode_update(event.update);
            }
            CommittedUiEvent::Ui {
                event: UiEvent::Hud(HudEvent::Health { health }),
                ..
            } if health >= 0 => {
                let current = health as f32;
                self.health = [current, current.max(self.health[1].max(DEFAULT_MAX_HEALTH))];
            }
            CommittedUiEvent::Ui {
                event: UiEvent::Text(text),
                ..
            } => {
                let body = strip_formatting(&text.message);
                let line = match text.source.as_deref().filter(|s| !s.is_empty()) {
                    Some(src) if matches!(text.kind, TextKind::Chat | TextKind::Whisper) => {
                        format!("<{}> {body}", strip_formatting(src))
                    }
                    _ => body,
                };
                if !line.trim().is_empty() {
                    if matches!(
                        text.kind,
                        TextKind::Tip | TextKind::Popup | TextKind::JukeboxPopup
                    ) {
                        self.action_bar = Some((line, now));
                    } else {
                        self.push_chat(line, now);
                    }
                }
            }
            CommittedUiEvent::Ui {
                event: UiEvent::Title(title),
                ..
            } if matches!(
                title.action,
                TitleAction::ActionBar | TitleAction::ActionBarJson
            ) =>
            {
                let clean = strip_formatting(&title.text);
                if !clean.trim().is_empty() {
                    self.action_bar = Some((clean, now));
                }
            }
            CommittedUiEvent::LocalAttributes { attributes, .. } => {
                self.apply_attributes(&attributes);
            }
            CommittedUiEvent::LocalSpawn { health, .. } => {
                self.apply_attributes(&health);
            }
            CommittedUiEvent::LocalMetadata { metadata, .. } => {
                self.apply_metadata(&metadata);
            }
            _ => {}
        }
    }

    pub fn push_chat(&mut self, line: String, now: Instant) {
        if self.chat_lines.len() >= MAX_CHAT_LINES {
            self.chat_lines.pop_front();
        }
        self.chat_lines.push_back((line, now));
    }

    pub fn prune_transient(&mut self, now: Instant) {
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

    fn apply_attributes(&mut self, attributes: &[ActorAttribute]) {
        for attr in attributes {
            let name = attr.name.as_ref();
            if name == Attribute::Health.wire_name() {
                if LocalPlayerStat::from_attribute(attr).is_some() {
                    self.health = [attr.current, attr.max.max(1.0)];
                }
            } else if name == Attribute::PlayerHunger.wire_name() {
                self.player.facts.apply_hunger_attribute(attr);
                if attr.current.is_finite() && attr.max.is_finite() && attr.max > 0.0 {
                    self.hunger = [attr.current.clamp(0.0, attr.max), attr.max];
                }
            } else if name == "minecraft:player.level" && attr.current.is_finite() {
                self.xp_level = attr.current.max(0.0) as i32;
            } else if name == "minecraft:player.experience" && attr.current.is_finite() {
                self.xp_progress = attr.current.clamp(0.0, 1.0);
            }
        }
    }

    fn apply_metadata(&mut self, metadata: &[ActorMetadata]) {
        const AIR_KEY: u32 = ActorDataKey::AirSupply.wire_value();
        const MAX_AIR_KEY: u32 = ActorDataKey::AirSupplyMax.wire_value();
        for entry in metadata {
            match (entry.key, &entry.value) {
                (AIR_KEY, ActorMetadataValue::Short(v)) => self.air_supply[0] = *v,
                (MAX_AIR_KEY, ActorMetadataValue::Short(v)) => self.air_supply[1] = (*v).max(1),
                _ => {}
            }
        }
    }

    /// Collects the server's authoritative Creative item catalog for the Block Picker menu.
    /// Placeable blocks appear first, followed by tools and items, deduplicated by `(id, metadata)`.
    pub fn creative_palette(&self) -> Vec<PaletteEntry> {
        let ledger = self.player.inventory.ledger();
        let Some(catalog) = ledger.creative_catalog() else {
            return Vec::new();
        };
        let mut blocks = Vec::new();
        let mut others = Vec::new();
        let mut seen = HashSet::new();
        for item in catalog.items.iter() {
            let Some(reg) = ledger.negotiated_item_entry(item.stack.network_id) else {
                continue;
            };
            let id = reg.identifier.to_string();
            let key = (id.clone(), item.stack.metadata);
            if !seen.insert(key) {
                continue;
            }
            let entry = PaletteEntry {
                label: pretty_item_name(&id).to_ascii_uppercase(),
                item_id: id,
                metadata: item.stack.metadata,
                creative_network_id: Some(item.creative_network_id),
                count: if item.stack.block_runtime_id != 0 {
                    64
                } else {
                    1
                },
            };
            if item.stack.block_runtime_id != 0 {
                blocks.push(entry);
            } else {
                others.push(entry);
            }
        }
        blocks.extend(others);
        blocks
    }

    /// Attempts a standard Bedrock creative take into `slot` (or the first empty hotbar slot).
    pub fn try_creative_take(&mut self, creative_network_id: u32, preferred_slot: u8) -> bool {
        let ledger = self.player.inventory.ledger_mut();
        if ledger
            .begin_creative_take(
                creative_network_id,
                CreativeDestination::Player(preferred_slot),
                None,
            )
            .is_ok()
        {
            return true;
        }
        for slot in 0..HOTBAR_SLOT_COUNT {
            if ledger
                .begin_creative_take(creative_network_id, CreativeDestination::Player(slot), None)
                .is_ok()
            {
                return true;
            }
        }
        false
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

/// Converts `"minecraft:oak_planks"` into `"Oak Planks"` for HUD labels.
pub fn pretty_item_name(identifier: &str) -> String {
    let raw = identifier.strip_prefix("minecraft:").unwrap_or(identifier);
    raw.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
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
