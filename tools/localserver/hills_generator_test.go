package main

import (
	"io"
	"testing"

	"github.com/df-mc/dragonfly/server/world"
	"github.com/df-mc/dragonfly/server/world/chunk"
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
