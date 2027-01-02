package main

import (
	"math"

	"github.com/df-mc/dragonfly/server/block"
	"github.com/df-mc/dragonfly/server/block/cube"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/df-mc/dragonfly/server/world/biome"
	"github.com/df-mc/dragonfly/server/world/chunk"
)

const (
	netherLavaY = 31
	// netherLampCell is the side of the squares of ceiling that can each hold a cluster of glowstone.
	netherLampCell = 11

	endPillars      = 10
	endPillarCircle = 42.0
)

// uniformBiomes describes a sub chunk that has a single biome.
func uniformBiomes(b world.Biome) (biomes [4][4][4]uint32) {
	for x := range biomes {
		for y := range biomes[x] {
			for z := range biomes[x][y] {
				biomes[x][y][z] = uint32(b.EncodeBiome())
			}
		}
	}
	return biomes
}

// netherGenerator creates the caverns behind the Nether portals of a hills world: netherrack around
// a sea of lava, lit by glowstone.
type netherGenerator struct {
	bedrock, netherrack, lava, glowstone, soulSand, quartzOre, goldOre uint32
	biomes                                                             [4][4][4]uint32
}

func newNetherGenerator() *netherGenerator {
	br := world.DefaultBlockRegistry
	br.Finalize()
	return &netherGenerator{
		bedrock:    br.BlockRuntimeID(block.Bedrock{}),
		netherrack: br.BlockRuntimeID(block.Netherrack{}),
		lava:       br.BlockRuntimeID(block.Lava{Depth: 8, Still: true}),
		glowstone:  br.BlockRuntimeID(block.Glowstone{}),
		soulSand:   br.BlockRuntimeID(block.SoulSand{}),
		quartzOre:  br.BlockRuntimeID(block.NetherQuartzOre{}),
		goldOre:    br.BlockRuntimeID(block.NetherGoldOre{}),
		biomes:     uniformBiomes(biome.NetherWastes{}),
	}
}

// netherCavern returns the highest block of the floor and the lowest of the ceiling at x and z.
// Walls have no space between them.
func netherCavern(x, z int) (floor, ceiling int) {
	xf, zf := float64(x), float64(z)
	low := 37 + 14*hillsNoise(xf/41+200, zf/41) + 5*hillsNoise(xf/13, zf/13+200)
	high := 90 + 16*hillsNoise(xf/37, zf/37-200) + 8*hillsNoise(xf/11-200, zf/11)
	if wall := hillsNoise(xf/53-400, zf/53+400) - 0.3; wall > 0 {
		low += 160 * wall
	}
	return int(low), int(high)
}

// netherLamp returns how far glowstone hangs from the ceiling at x and z.
func netherLamp(x, z int) int {
	cellX, cellZ := int(math.Floor(float64(x)/netherLampCell)), int(math.Floor(float64(z)/netherLampCell))
	h := hillsHash(cellX, 127, cellZ)
	if h%3 != 0 {
		return 0
	}
	middleX := cellX*netherLampCell + 3 + int((h>>8)%5)
	middleZ := cellZ*netherLampCell + 3 + int((h>>16)%5)
	return 4 - terrainAbs(x-middleX) - terrainAbs(z-middleZ)
}

func (g *netherGenerator) GenerateChunk(pos world.ChunkPos, c *chunk.Chunk) {
	minY, maxY := c.Range().Min(), c.Range().Max()
	for y := minY; y <= maxY; y += 16 {
		c.SetBiomeSection(int16(y), g.biomes)
	}
	for x := 0; x < 16; x++ {
		for z := 0; z < 16; z++ {
			wx, wz := int(pos[0])*16+x, int(pos[1])*16+z
			floor, ceiling := netherCavern(wx, wz)
			lamp := netherLamp(wx, wz)
			soul := floor > netherLavaY && hillsNoise(float64(wx)/29+90, float64(wz)/29) > 0.35
			for y := minY; y <= maxY; y++ {
				id := g.netherrack
				switch h := hillsHash(wx, y, wz); {
				case y == minY || y == maxY:
					id = g.bedrock
				case y > floor && y < ceiling:
					switch {
					case y <= netherLavaY:
						id = g.lava
					case y >= ceiling-lamp:
						id = g.glowstone
					default:
						continue
					}
				case soul && y > floor-3 && y <= floor:
					id = g.soulSand
				case h%70 == 0:
					id = g.quartzOre
				case h%110 == 0:
					id = g.goldOre
				}
				c.SetBlock(uint8(x), int16(y), uint8(z), 0, id)
			}
		}
	}
}

func (*netherGenerator) DefaultSpawn(world.Dimension) cube.Pos {
	floor, _ := netherCavern(0, 0)
	return cube.Pos{0, max(floor, netherLavaY) + 1, 0}
}

// endGenerator creates the island behind the End portals of a hills world. No dragon guards it, so
// the portal back is open from the start.
type endGenerator struct {
	endStone, obsidian, portal uint32
	frames                     [4]uint32
	biomes                     [4][4][4]uint32
}

func newEndGenerator() *endGenerator {
	br := world.DefaultBlockRegistry
	br.Finalize()
	g := &endGenerator{
		endStone: br.BlockRuntimeID(block.EndStone{}),
		obsidian: br.BlockRuntimeID(block.Obsidian{}),
		portal:   br.BlockRuntimeID(block.EndPortal{}),
		biomes:   uniformBiomes(biome.End{}),
	}
	for _, facing := range cube.Directions() {
		g.frames[facing] = br.BlockRuntimeID(block.EndPortalFrame{Eye: true, Facing: facing})
	}
	return g
}

// endIsland returns the lowest and the highest block of the island at x and z. There is none if
// the highest is below the lowest. The land is flat under the portal in the middle and where
// Dragonfly puts its arrival platform, 100 blocks away with its top at y = 48.
func endIsland(x, z int) (low, high int) {
	if terrainAbs(x) <= 4 && terrainAbs(z) <= 4 {
		x, z = 0, 0
	}
	xf, zf := float64(x), float64(z)
	inland := 1 - math.Hypot(xf, zf)/(120+10*hillsNoise(xf/23, zf/23))
	if inland <= 0 {
		return 1, 0
	}
	hills := min(max(inland-0.25, 0)*3, 1)
	top := 48 + hills*(10+4*hillsNoise(xf/19+50, zf/19))
	return int(top - 3 - 42*math.Sqrt(inland) + 4*hillsNoise(xf/9, zf/9+50)), int(top)
}

// endPillar returns the top of the obsidian pillar at x and z, or 0.
func endPillar(x, z int) int {
	for i := range endPillars {
		angle := 2 * math.Pi * float64(i) / endPillars
		dx, dz := float64(x)-endPillarCircle*math.Cos(angle), float64(z)-endPillarCircle*math.Sin(angle)
		if math.Hypot(dx, dz) < 2.5+float64(i%3) {
			return 76 + 3*i
		}
	}
	return 0
}

// exit returns the part at x and z of the portal back to the Overworld, which lies open on the
// middle of the island.
func (g *endGenerator) exit(x, z int) (id uint32, ok bool) {
	switch across, along := terrainAbs(x), terrainAbs(z); {
	case across < 2 && along < 2:
		return g.portal, true
	case across < 2 && z == 2:
		return g.frames[cube.North], true
	case across < 2 && z == -2:
		return g.frames[cube.South], true
	case along < 2 && x == 2:
		return g.frames[cube.West], true
	case along < 2 && x == -2:
		return g.frames[cube.East], true
	}
	return 0, false
}

func (g *endGenerator) GenerateChunk(pos world.ChunkPos, c *chunk.Chunk) {
	minY, maxY := c.Range().Min(), c.Range().Max()
	for y := minY; y <= maxY; y += 16 {
		c.SetBiomeSection(int16(y), g.biomes)
	}
	for x := 0; x < 16; x++ {
		for z := 0; z < 16; z++ {
			wx, wz := int(pos[0])*16+x, int(pos[1])*16+z
			low, high := endIsland(wx, wz)
			for y := max(low, minY); y <= high; y++ {
				c.SetBlock(uint8(x), int16(y), uint8(z), 0, g.endStone)
			}
			for y := high + 1; y <= endPillar(wx, wz); y++ {
				c.SetBlock(uint8(x), int16(y), uint8(z), 0, g.obsidian)
			}
			if id, ok := g.exit(wx, wz); ok {
				c.SetBlock(uint8(x), int16(high+1), uint8(z), 0, id)
			}
		}
	}
}

func (*endGenerator) DefaultSpawn(world.Dimension) cube.Pos {
	_, high := endIsland(100, 0)
	return cube.Pos{100, high + 1, 0}
}
