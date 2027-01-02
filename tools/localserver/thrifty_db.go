package main

import (
	"errors"
	"fmt"
	"hash/maphash"
	"log/slog"
	"slices"
	"sync"
	"time"

	"github.com/df-mc/dragonfly/server"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/df-mc/dragonfly/server/world/chunk"
	"github.com/df-mc/dragonfly/server/world/mcdb"
	"github.com/df-mc/goleveldb/leveldb/opt"
)

const (
	// lowMemoryUnloadInterval is how often land out of sight is unloaded. In Dragonfly's two
	// minutes a fast traveller leaves more behind than a small memory limit holds.
	lowMemoryUnloadInterval = 10 * time.Second
	// lowMemoryDatabaseBuffer replaces LevelDB's 4 MiB of pending writes and 8 MiB of read cache.
	lowMemoryDatabaseBuffer = opt.MiB
)

// serverConfig opens the databases of uc, with small buffers in low memory mode.
func (s settings) serverConfig(uc server.UserConfig, log *slog.Logger) (server.Config, error) {
	if !s.lowMemory {
		return uc.Config(log)
	}
	saved := uc.World.SaveData
	uc.World.SaveData = false
	conf, err := uc.Config(log)
	if err != nil {
		return conf, err
	}
	conf.ChunkUnloadInterval = lowMemoryUnloadInterval
	if !saved {
		return conf, nil
	}
	db, err := mcdb.Config{Log: log, LDBOptions: &opt.Options{
		BlockCacheCapacity: lowMemoryDatabaseBuffer,
		WriteBuffer:        lowMemoryDatabaseBuffer,
	}}.Open(uc.World.Folder)
	if err != nil {
		return conf, errors.Join(fmt.Errorf("create world provider: %w", err), conf.PlayerProvider.Close())
	}
	conf.WorldProvider = db
	return conf, nil
}

// writeSparingly stores land as it is generated and later only if it changed, so that frequent
// saves have little to write. Dragonfly would write all that was generated or ticked since the
// start with each save, which keeps a USB stick, and a console that runs from it, busy for seconds.
func writeSparingly(conf *server.Config, log *slog.Logger) {
	db, ok := conf.WorldProvider.(*mcdb.DB)
	if !ok {
		return
	}
	thrifty := &thriftyDB{DB: db, seed: maphash.MakeSeed(), written: make(map[columnPlace]uint64)}
	conf.WorldProvider = thrifty
	if generator := conf.Generator; generator != nil {
		conf.Generator = func(dim world.Dimension) world.Generator {
			return storingGenerator{Generator: generator(dim), dim: dim, db: thrifty, log: log}
		}
	}
}

// thriftyDB is a world database that leaves a column alone if it holds the same one already.
type thriftyDB struct {
	*mcdb.DB
	seed maphash.Seed
	mu   sync.Mutex
	// written has the digest of each column as last written since the start.
	written map[columnPlace]uint64
}

type columnPlace struct {
	pos world.ChunkPos
	dim world.Dimension
}

// LoadColumn reads a column without the players that older versions stored with it.
func (db *thriftyDB) LoadColumn(pos world.ChunkPos, dim world.Dimension) (*chunk.Column, error) {
	col, err := db.DB.LoadColumn(pos, dim)
	if err != nil {
		return col, err
	}
	return withoutPlayers(col), nil
}

// withoutPlayers returns a column without the players in it, who are saved by themselves. A player
// stored with two columns, as a power cut can leave them, is deleted with the first column that
// forgets them, and the second then loads none of its entities.
func withoutPlayers(col *chunk.Column) *chunk.Column {
	rest := *col
	rest.Entities = slices.DeleteFunc(slices.Clone(col.Entities), func(e chunk.Entity) bool {
		return e.Data["identifier"] == player.Type.EncodeEntity()
	})
	return &rest
}

// StoreColumn writes a column unless it is the one last written.
func (db *thriftyDB) StoreColumn(pos world.ChunkPos, dim world.Dimension, col *chunk.Column) error {
	col = withoutPlayers(col)
	db.mu.Lock()
	defer db.mu.Unlock()
	place := columnPlace{pos: pos, dim: dim}
	sum, still := db.digest(col)
	if last, ok := db.written[place]; ok && still && last == sum {
		return nil
	}
	delete(db.written, place)
	if err := db.DB.StoreColumn(pos, dim, col); err != nil {
		return err
	}
	if still {
		db.written[place] = sum
	}
	return nil
}

// digest sums up a column. One with entities or scheduled updates is never still: they change
// from tick to tick.
func (db *thriftyDB) digest(col *chunk.Column) (sum uint64, still bool) {
	if len(col.Entities) != 0 || len(col.ScheduledBlocks) != 0 {
		return 0, false
	}
	var h maphash.Hash
	h.SetSeed(db.seed)
	data := chunk.Encode(col.Chunk, chunk.NetworkEncoding)
	for _, part := range append(data.SubChunks, data.Biomes) {
		_, _ = fmt.Fprint(&h, len(part), ":")
		_, _ = h.Write(part)
	}
	blockEntities := slices.Clone(col.BlockEntities)
	slices.SortFunc(blockEntities, func(a, b chunk.BlockEntity) int { return slices.Compare(a.Pos[:], b.Pos[:]) })
	for _, b := range blockEntities {
		_, _ = fmt.Fprintf(&h, "%v%#v", b.Pos, b.Data)
	}
	_, _ = fmt.Fprint(&h, col.Chunk.LegacyStates())
	return h.Sum64(), true
}

// storingGenerator stores each column it generates.
type storingGenerator struct {
	world.Generator
	dim world.Dimension
	db  *thriftyDB
	log *slog.Logger
}

// GenerateChunk generates and stores a column. One that cannot be stored is left to the next save.
func (g storingGenerator) GenerateChunk(pos world.ChunkPos, c *chunk.Chunk) {
	g.Generator.GenerateChunk(pos, c)
	c.Compact()
	if err := g.db.StoreColumn(pos, g.dim, &chunk.Column{Chunk: c}); err != nil {
		g.log.Error("store generated chunk: "+err.Error(), "X", pos[0], "Z", pos[1])
	}
}
