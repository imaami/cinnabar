//! A small world for tests, changed by the packets a server would send.

use chunk_pipeline::WorldStream;
use gameplay::movement::PhysicsCollisionRegistries;
use protocol::{
    BlockEntityUpdateEvent, BlockUpdateEvent, LevelChunkEvent, LevelChunkMode, WorldBootstrap,
    WorldEvent,
};
use protocol_ids::SEQUENTIAL_AIR_NETWORK_ID;
use test_time::eventually;

pub const AIR: &str = "minecraft:air";
pub const PLAYER: u64 = 1;

/// One column of air around `eye`, at the corner of the world where x and z are 0 to 15.
pub struct TestWorld {
    pub stream: WorldStream,
    pub registries: PhysicsCollisionRegistries,
    pub eye: [f32; 3],
}

impl TestWorld {
    pub fn new(eye: [f32; 3]) -> Self {
        let registry = assets::pinned_block_registry_bytes();
        let version = assets::active_content_registry_protocol();
        let records = assets::read_registry_for_protocol(registry, version).unwrap();
        let physics = include_bytes!("../../../../../crates/assets/data/block-physics-v2259.bin");
        let registries =
            PhysicsCollisionRegistries::from_assets(registry, &records, physics, version).unwrap();
        let stream = WorldStream::new(WorldBootstrap {
            dimension: 0,
            local_player_runtime_id: PLAYER,
            local_player_unique_id: PLAYER as i64,
            player_position: eye,
            world_spawn_position: [0; 3],
            air_network_id: SEQUENTIAL_AIR_NETWORK_ID,
            block_network_ids_are_hashes: false,
        });
        let mut world = Self {
            stream,
            registries,
            eye,
        };
        let base = protocol::vanilla_dimension_range(0)
            .unwrap()
            .base_sub_chunk_y;
        let mut payload = Vec::new();
        for _ in base..=0 {
            payload.extend_from_slice(&[8, 1, 1]);
            varint(SEQUENTIAL_AIR_NETWORK_ID * 2, &mut payload);
        }
        world.receive(WorldEvent::LevelChunk(LevelChunkEvent {
            dimension: 0,
            x: 0,
            z: 0,
            mode: LevelChunkMode::Inline {
                count: (1 - base) as usize,
            },
            payload,
        }));
        world
    }

    /// Lets the world take in `event`.
    pub fn receive(&mut self, event: WorldEvent) {
        let sequence = self.stream.committed_sequence() + 1;
        self.stream.submit(sequence, event).unwrap();
        eventually("the world to change", || {
            self.stream.poll(self.eye, 0);
            self.stream.committed_sequence() == sequence
        });
    }

    /// Puts the last state of `name` at `position`. For a bed that is the half with the pillow,
    /// which draws all of it.
    pub fn set_block(&mut self, position: [i32; 3], name: &str) {
        self.receive(WorldEvent::BlockUpdates(vec![BlockUpdateEvent {
            dimension: 0,
            position,
            layer: 0,
            network_id: block_id(name),
        }]));
    }

    pub fn set_block_entity(&mut self, position: [i32; 3], name: &str, nbt: Vec<u8>) {
        self.set_block(position, name);
        self.receive(WorldEvent::BlockEntityUpdate(BlockEntityUpdateEvent {
            dimension: 0,
            position,
            nbt,
        }));
    }
}

/// The network id of the last state of `name`.
pub fn block_id(name: &str) -> u32 {
    let registry = assets::pinned_block_registry_bytes();
    let version = assets::active_content_registry_protocol();
    let blocks = assets::read_registry_for_protocol(registry, version).unwrap();
    let block = blocks.iter().rfind(|block| block.name.as_ref() == name);
    block
        .unwrap_or_else(|| panic!("no block {name}"))
        .sequential_id
}

fn varint(mut value: u32, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// A field of a block entity's record.
pub enum Field<'a> {
    Int(i32),
    Text(&'a str),
}

/// The record of a block entity as it travels over the network.
pub fn record(id: &str, fields: &[(&str, Field<'_>)]) -> Vec<u8> {
    let string = |value: &str, out: &mut Vec<u8>| {
        varint(value.len() as u32, out);
        out.extend_from_slice(value.as_bytes());
    };
    let mut nbt = vec![10, 0];
    for (name, value) in std::iter::once(&("id", Field::Text(id))).chain(fields) {
        nbt.push(if matches!(value, Field::Int(_)) { 3 } else { 8 });
        string(name, &mut nbt);
        match value {
            Field::Int(value) => varint(((value << 1) ^ (value >> 31)) as u32, &mut nbt),
            Field::Text(value) => string(value, &mut nbt),
        }
    }
    nbt.push(0);
    nbt
}
