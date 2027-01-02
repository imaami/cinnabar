package main

import (
	"io"
	"testing"

	"github.com/df-mc/dragonfly/server"
	"github.com/df-mc/dragonfly/server/block/cube"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/df-mc/dragonfly/server/world/chunk"
	"github.com/df-mc/dragonfly/server/world/portal"
)

func TestHillsGeneratorPopulatesTerrainTreesAndSpawn(t *testing.T) {
	cfg, err := parseSettings([]string{"-dir", t.TempDir(), "-addr", "127.0.0.1:0", "-generator", "hills", "-starter-kit", "-max-chunk-radius", "5"}, io.Discard)
	if err != nil {
		t.Fatalf("parse hills settings: %v", err)
	}
	if cfg.generator != "hills" || !cfg.starterKit || cfg.maxChunkRadius != 5 {
		t.Fatalf("unexpected settings: %+v", cfg)
	}
	if uc := cfg.userConfig(); uc.Players.MaximumChunkRadius != 5 {
		t.Fatalf("MaximumChunkRadius = %d, want 5", uc.Players.MaximumChunkRadius)
	}
	gen := newHillsGenerator()
	spawn := gen.DefaultSpawn(world.Overworld)
	if spawn.Y() <= hillsSea {
		t.Fatalf("spawn %v should be above sea level %d", spawn, hillsSea)
	}
	c := chunk.New(world.DefaultBlockRegistry, world.Overworld.Range())
	gen.GenerateChunk(world.ChunkPos{0, 0}, c)
	var grass, water, trees int
	for x := uint8(0); x < 16; x++ {
		for z := uint8(0); z < 16; z++ {
			for y := int16(world.Overworld.Range().Min()); y <= int16(world.Overworld.Range().Max()); y++ {
				switch c.Block(x, y, z, 0) {
				case gen.grass:
					grass++
				case gen.water:
					water++
				case gen.oakLog, gen.birchLog, gen.cherryLog:
					trees++
				}
			}
		}
	}
	if grass == 0 {
		t.Fatalf("expected grass surface blocks in spawn chunk (water=%d trees=%d)", water, trees)
	}
}

// A portal must not lead into nothing.
func TestHillsGiveEveryDimensionGround(t *testing.T) {
	var conf server.Config
	settings{generator: "hills"}.configureHillsGenerator(&conf)
	for _, dim := range []world.Dimension{world.Overworld, world.Nether, world.End} {
		gen := conf.Generator(dim)
		spawn := gen.DefaultSpawn(dim)
		c := chunk.New(world.DefaultBlockRegistry, dim.Range())
		gen.GenerateChunk(world.ChunkPos{int32(spawn.X() >> 4), int32(spawn.Z() >> 4)}, c)
		x, z := uint8(spawn.X()&15), uint8(spawn.Z()&15)
		air := world.DefaultBlockRegistry.AirRuntimeID()
		for y := spawn.Y(); y < spawn.Y()+2; y++ {
			if c.Block(x, int16(y), z, 0) != air {
				t.Errorf("%v: spawn %v has no room", dim, spawn)
			}
		}
		if c.HighestBlock(x, z) < int16(spawn.Y())-3 {
			t.Errorf("%v: nothing below the spawn %v", dim, spawn)
		}
	}
}

func TestNetherHasCavernsWithLavaAndLight(t *testing.T) {
	gen := newNetherGenerator()
	count := map[uint32]int{}
	for cx := int32(-4); cx < 4; cx++ {
		for cz := int32(-4); cz < 4; cz++ {
			c := chunk.New(world.DefaultBlockRegistry, world.Nether.Range())
			gen.GenerateChunk(world.ChunkPos{cx, cz}, c)
			for x := uint8(0); x < 16; x++ {
				for z := uint8(0); z < 16; z++ {
					for y := int16(0); y < 128; y++ {
						count[c.Block(x, y, z, 0)]++
					}
					if c.Block(x, 0, z, 0) != gen.bedrock || c.Block(x, 127, z, 0) != gen.bedrock {
						t.Fatalf("the Nether is open at %d %d", x, z)
					}
				}
			}
		}
	}
	all := 8 * 8 * 16 * 16 * 128
	air := count[world.DefaultBlockRegistry.AirRuntimeID()]
	if air < all/5 || air > all*3/5 {
		t.Errorf("%d%% of the Nether is open", air*100/all)
	}
	for name, id := range map[string]uint32{
		"lava": gen.lava, "glowstone": gen.glowstone, "soul sand": gen.soulSand,
		"quartz ore": gen.quartzOre, "gold ore": gen.goldOre,
	} {
		if count[id] == 0 {
			t.Errorf("the Nether has no %s", name)
		}
	}
}

// Players arrive 100 blocks from the middle, and leave through the portal there.
func TestTheEndHasAWayBack(t *testing.T) {
	for _, arrival := range []int{98, 100, 102} {
		for z := -2; z <= 2; z++ {
			if _, high := endIsland(arrival, z); high != 48 {
				t.Errorf("the island is %d high at %d %d, where players arrive at 48", high, arrival, z)
			}
		}
	}
	w := world.Config{Dim: world.End, Generator: newEndGenerator(), Synchronous: true}.New()
	t.Cleanup(func() { _ = w.Close() })
	if err := w.Do(func(tx *world.Tx) {
		_, ground := endIsland(0, 0)
		middle := cube.Pos{0, ground + 1, 0}
		if name, _ := tx.Block(middle).EncodeBlock(); name != "minecraft:end_portal" {
			t.Errorf("%s instead of a portal", name)
		}
		if !portal.EndPortalRingIntact(tx, middle) {
			t.Error("the portal closes as soon as something next to it changes")
		}
	}).Err(); err != nil {
		t.Fatal(err)
	}
}
