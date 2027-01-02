package main

import (
	"fmt"
	"math"
	"strings"

	"github.com/df-mc/dragonfly/server"
	"github.com/df-mc/dragonfly/server/block"
	"github.com/df-mc/dragonfly/server/block/cube"
	"github.com/df-mc/dragonfly/server/cmd"
	"github.com/df-mc/dragonfly/server/item"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/df-mc/dragonfly/server/world/biome"
	"github.com/df-mc/dragonfly/server/world/chunk"
)

const (
	hillsSeed     uint64 = 0x5448454131323030 // "THEA1200"
	hillsSea             = 62
	hillsCaveMinY        = 6
	hillsCaveMaxY        = 320
)

// hillsGenerator creates a natural playable overworld with wooded hills, flower meadows,
// sandy rivers, oak/birch/cherry trees, caves and underground ores.
type hillsGenerator struct {
	stone, dirt, grass, bedrock, water, sand, gravel, clay uint32
	coalOre, ironOre, goldOre, diamondOre                  uint32
	oakLog, oakLeaves, birchLog, birchLeaves               uint32
	cherryLog, cherryLeaves                                uint32
	shortGrass, sugarCane                                  uint32
	flowers                                                []uint32
	plainsSection                                          [4][4][4]uint32
	caveSinY11                                             [hillsCaveMaxY + 1]float64
	caveSinY8                                              [hillsCaveMaxY + 1]float64
}

func newHillsGenerator() hillsGenerator {
	br := world.DefaultBlockRegistry
	br.Finalize()
	plainsBiome := uint32(biome.Plains{}.EncodeBiome())
	var plainsSection [4][4][4]uint32
	for x := range plainsSection {
		for y := range plainsSection[x] {
			for z := range plainsSection[x][y] {
				plainsSection[x][y][z] = plainsBiome
			}
		}
	}
	var caveSinY11, caveSinY8 [hillsCaveMaxY + 1]float64
	for y := 0; y <= hillsCaveMaxY; y++ {
		yf := float64(y)
		caveSinY11[y] = math.Sin(yf / 11)
		caveSinY8[y] = math.Sin(yf / 8)
	}
	return hillsGenerator{
		stone:        br.BlockRuntimeID(block.Stone{}),
		dirt:         br.BlockRuntimeID(block.Dirt{}),
		grass:        br.BlockRuntimeID(block.Grass{}),
		bedrock:      br.BlockRuntimeID(block.Bedrock{}),
		water:        br.BlockRuntimeID(block.Water{Depth: 8, Still: true}),
		sand:         br.BlockRuntimeID(block.Sand{}),
		gravel:       br.BlockRuntimeID(block.Gravel{}),
		clay:         br.BlockRuntimeID(block.Clay{}),
		coalOre:      br.BlockRuntimeID(block.CoalOre{}),
		ironOre:      br.BlockRuntimeID(block.IronOre{}),
		goldOre:      br.BlockRuntimeID(block.GoldOre{}),
		diamondOre:   br.BlockRuntimeID(block.DiamondOre{}),
		oakLog:       br.BlockRuntimeID(block.Log{Wood: block.OakWood(), Axis: cube.Y}),
		oakLeaves:    br.BlockRuntimeID(block.Leaves{Type: block.OakLeaves(), Persistent: true}),
		birchLog:     br.BlockRuntimeID(block.Log{Wood: block.BirchWood(), Axis: cube.Y}),
		birchLeaves:  br.BlockRuntimeID(block.Leaves{Type: block.BirchLeaves(), Persistent: true}),
		cherryLog:    br.BlockRuntimeID(block.Log{Wood: block.CherryWood(), Axis: cube.Y}),
		cherryLeaves: br.BlockRuntimeID(block.Leaves{Type: block.CherryLeaves(), Persistent: true}),
		shortGrass:   br.BlockRuntimeID(block.ShortGrass{}),
		sugarCane:    br.BlockRuntimeID(block.SugarCane{}),
		flowers: []uint32{
			br.BlockRuntimeID(block.Flower{Type: block.Poppy()}),
			br.BlockRuntimeID(block.Flower{Type: block.Dandelion()}),
			br.BlockRuntimeID(block.Flower{Type: block.PinkTulip()}),
			br.BlockRuntimeID(block.Flower{Type: block.Cornflower()}),
			br.BlockRuntimeID(block.Flower{Type: block.OxeyeDaisy()}),
			br.BlockRuntimeID(block.Flower{Type: block.AzureBluet()}),
		},
		plainsSection: plainsSection,
		caveSinY11:    caveSinY11,
		caveSinY8:     caveSinY8,
	}
}

func hillsHash(x, y, z int) uint64 {
	v := uint64(int64(x))*0x9e3779b185ebca87 ^
		uint64(int64(y))*0x94d049bb133111eb ^
		uint64(int64(z))*0xc2b2ae3d27d4eb4f ^ hillsSeed
	v ^= v >> 30
	v *= 0xbf58476d1ce4e5b9
	v ^= v >> 27
	v *= 0x94d049bb133111eb
	return v ^ (v >> 31)
}

func hillsNoise(x, z float64) float64 {
	ix, iz := int(math.Floor(x)), int(math.Floor(z))
	fx, fz := x-float64(ix), z-float64(iz)
	fx = fx * fx * (3 - 2*fx)
	fz = fz * fz * (3 - 2*fz)
	sample := func(cx, cz int) float64 {
		return float64(hillsHash(cx, 0, cz)>>11)/float64(uint64(1)<<53)*2 - 1
	}
	a := sample(ix, iz)*(1-fx) + sample(ix+1, iz)*fx
	b := sample(ix, iz+1)*(1-fx) + sample(ix+1, iz+1)*fx
	return a*(1-fz) + b*fz
}

func hillsHeight(x, z int) int {
	xf, zf := float64(x), float64(z)
	river := math.Abs(zf - 28*math.Sin(xf/85) - 18)
	h := 72.0 + 18*hillsNoise(xf/96, zf/96) + 8*hillsNoise(xf/32, zf/32) + 2.5*hillsNoise(xf/11, zf/11)
	h -= 24 * math.Exp(-river*river/450)
	if hillsNoise(xf/72+13, zf/72-19) > 0.35 {
		h += 12 * (hillsNoise(xf/72+13, zf/72-19) - 0.35) / 0.65
	}
	return int(math.Round(h))
}

func (g hillsGenerator) undergroundBlock(wx, y, wz int) uint32 {
	h := hillsHash(wx, y, wz)
	switch {
	case y <= 14 && h%110 == 0:
		return g.diamondOre
	case y <= 32 && h%65 == 0:
		return g.goldOre
	case y <= 54 && h%32 == 0:
		return g.ironOre
	case y <= 74 && h%22 == 0:
		return g.coalOre
	case y <= 48 && h%40 == 0:
		return g.gravel
	default:
		return g.stone
	}
}

func (g hillsGenerator) GenerateChunk(pos world.ChunkPos, c *chunk.Chunk) {
	minY, maxY := c.Range().Min(), c.Range().Max()
	ox, oz := int(pos[0])*16, int(pos[1])*16

	// Fill every 16-block biome section with a 0-bit uniform Plains palette (zero index words).
	for y := minY; y <= maxY; y += 16 {
		c.SetBiomeSection(int16(y), g.plainsSection)
	}

	var sinX19 [16]float64
	var sinZ23 [16]float64
	for i := 0; i < 16; i++ {
		sinX19[i] = math.Sin(float64(ox+i) / 19)
		sinZ23[i] = math.Sin(float64(oz+i) / 23)
	}

	for x := 0; x < 16; x++ {
		wx := ox + x
		wxf := float64(wx)
		sx19 := sinX19[x]
		for z := 0; z < 16; z++ {
			wz := oz + z
			top := hillsHeight(wx, wz)
			capY := min(max(top, hillsSea), maxY)
			caveXZ := sx19 + sinZ23[z]
			caveCosXZ := math.Cos(wxf/31 - float64(wz)/29)
			caveHi := min(top-4, hillsCaveMaxY)
			for y := minY; y <= capY; y++ {
				var id uint32
				switch {
				case y == minY:
					id = g.bedrock
				case y > top:
					id = g.water
				case y >= hillsCaveMinY && y <= caveHi &&
					math.Abs(caveXZ+g.caveSinY11[y]) < 0.24 &&
					math.Abs(caveCosXZ+g.caveSinY8[y]) < 0.44:
					continue
				case y == top && top < hillsSea-2:
					if hillsHash(wx, y, wz)%5 == 0 {
						id = g.clay
					} else {
						id = g.sand
					}
				case y == top && top <= hillsSea+1:
					id = g.sand
				case y == top:
					id = g.grass
				case y > top-4:
					if top <= hillsSea+1 {
						id = g.sand
					} else {
						id = g.dirt
					}
				default:
					id = g.undergroundBlock(wx, y, wz)
				}
				c.SetBlock(uint8(x), int16(y), uint8(z), 0, id)
			}
			// Flowers, short grass and riverbank sugar cane.
			if top > hillsSea+1 && top+1 <= maxY {
				fh := hillsHash(wx, top, wz)
				if fh%11 == 0 {
					c.SetBlock(uint8(x), int16(top+1), uint8(z), 0, g.shortGrass)
				} else if fh%29 == 0 {
					flower := g.flowers[int((fh>>8)%uint64(len(g.flowers)))]
					c.SetBlock(uint8(x), int16(top+1), uint8(z), 0, flower)
				}
			} else if top == hillsSea+1 && top+2 <= maxY && hillsHash(wx, top, wz)%23 == 0 {
				if hillsHeight(wx+1, wz) < hillsSea || hillsHeight(wx-1, wz) < hillsSea ||
					hillsHeight(wx, wz+1) < hillsSea || hillsHeight(wx, wz-1) < hillsSea {
					c.SetBlock(uint8(x), int16(top+1), uint8(z), 0, g.sugarCane)
					c.SetBlock(uint8(x), int16(top+2), uint8(z), 0, g.sugarCane)
				}
			}
		}
	}

	// Scatter oak, birch and cherry trees across wooded patches.
	for gx := int(math.Floor(float64(ox-3) / 10)); gx <= int(math.Floor(float64(ox+18)/10)); gx++ {
		for gz := int(math.Floor(float64(oz-3) / 10)); gz <= int(math.Floor(float64(oz+18)/10)); gz++ {
			h := hillsHash(gx, 77, gz)
			if h%3 == 0 {
				continue
			}
			x := gx*10 + int((h>>8)%6) + 2
			z := gz*10 + int((h>>16)%6) + 2
			// Keep a small clear meadow around world spawn (0, 0).
			if x*x+z*z < 36 {
				continue
			}
			y := hillsHeight(x, z)
			if y <= hillsSea+2 {
				continue
			}
			logID, leavesID := g.oakLog, g.oakLeaves
			switch (h >> 28) % 6 {
			case 0, 1:
				logID, leavesID = g.birchLog, g.birchLeaves
			case 2:
				logID, leavesID = g.cherryLog, g.cherryLeaves
			}
			height := 4 + int((h>>24)%3)
			put := func(wx, wy, wz int, id uint32) {
				if wx >= ox && wx < ox+16 && wz >= oz && wz < oz+16 && wy <= maxY {
					c.SetBlock(uint8(wx-ox), int16(wy), uint8(wz-oz), 0, id)
				}
			}
			for dy := height - 2; dy <= height+1; dy++ {
				for dx := -2; dx <= 2; dx++ {
					for dz := -2; dz <= 2; dz++ {
						if terrainAbs(dx)+terrainAbs(dz) == 4 && dy != height-1 {
							continue
						}
						put(x+dx, y+dy, z+dz, leavesID)
					}
				}
			}
			for dy := 1; dy <= height; dy++ {
				put(x, y+dy, z, logID)
			}
		}
	}
}

func (hillsGenerator) DefaultSpawn(world.Dimension) cube.Pos {
	return cube.Pos{0, max(hillsHeight(0, 0), hillsSea) + 2, 0}
}

func (s settings) configureHillsGenerator(conf *server.Config) {
	if s.generator != "hills" {
		return
	}
	conf.Generator = func(dim world.Dimension) world.Generator {
		if dim == world.Overworld {
			return newHillsGenerator()
		}
		return world.NopGenerator{}
	}
	conf.ChunkLoadWorkers = s.chunkWorkers
}

// giveStarterKit populates an empty creative hotbar with building blocks and a pickaxe.
// Other modes earn their items.
func giveStarterKit(p *player.Player) {
	if !p.GameMode().CreativeInventory() {
		return
	}
	inv := p.Inventory()
	for slot := 0; slot < 9; slot++ {
		if st, err := inv.Item(slot); err == nil && !st.Empty() {
			return
		}
	}
	kit := []struct {
		name  string
		count int
	}{
		{"minecraft:oak_planks", 64},
		{"minecraft:cobblestone", 64},
		{"minecraft:oak_log", 64},
		{"minecraft:glass", 64},
		{"minecraft:brick_block", 64},
		{"minecraft:white_wool", 64},
		{"minecraft:torch", 64},
		{"minecraft:poppy", 64},
		{"minecraft:diamond_pickaxe", 1},
	}
	for slot, entry := range kit {
		it, ok := world.ItemByName(entry.name, 0)
		if !ok {
			continue
		}
		_ = inv.SetItem(slot, item.NewStack(it, entry.count))
	}
}

// gameModeArg selects survival, creative or adventure for /gamemode.
type gameModeArg string

func (gameModeArg) Type() string { return "GameMode" }

func (gameModeArg) Options(cmd.Source) []string {
	return []string{"creative", "survival", "adventure"}
}

type gameModeCmd struct {
	Mode gameModeArg `cmd:"mode"`
}

func (g gameModeCmd) Run(src cmd.Source, o *cmd.Output, _ *world.Tx) {
	p, ok := src.(*player.Player)
	if !ok {
		o.Error("only players can change game mode")
		return
	}
	switch strings.ToLower(string(g.Mode)) {
	case "creative", "c", "1":
		p.SetGameMode(world.GameModeCreative)
		o.Printf("Game mode set to Creative")
	case "survival", "s", "0":
		p.SetGameMode(world.GameModeSurvival)
		o.Printf("Game mode set to Survival")
	case "adventure", "a", "2":
		p.SetGameMode(world.GameModeAdventure)
		o.Printf("Game mode set to Adventure")
	default:
		o.Errorf("unknown game mode %q", g.Mode)
	}
}

// setSlotCmd puts a vanilla item directly into a hotbar slot (0..8) for local creative palettes.
type setSlotCmd struct {
	Slot  int                 `cmd:"slot"`
	Name  string              `cmd:"item"`
	Count cmd.Optional[int]   `cmd:"count"`
	Data  cmd.Optional[int16] `cmd:"data"`
}

func (s setSlotCmd) Run(src cmd.Source, o *cmd.Output, _ *world.Tx) {
	p, ok := src.(*player.Player)
	if !ok {
		o.Error("only players can set inventory slots")
		return
	}
	if s.Slot < 0 || s.Slot >= 9 {
		o.Error("slot must be between 0 and 8")
		return
	}
	name := s.Name
	if !strings.Contains(name, ":") {
		name = "minecraft:" + name
	}
	it, ok := world.ItemByName(name, s.Data.LoadOr(0))
	if !ok {
		o.Errorf("unknown item %s", name)
		return
	}
	count := s.Count.LoadOr(64)
	probe := item.NewStack(it, 1)
	if count > probe.MaxCount() {
		count = probe.MaxCount()
	}
	if count < 1 {
		count = 1
	}
	if err := p.Inventory().SetItem(s.Slot, item.NewStack(it, count)); err != nil {
		o.Error(fmt.Sprintf("set slot %d: %v", s.Slot, err))
		return
	}
	o.Printf("Set slot %d to %d %s", s.Slot, count, name)
}
