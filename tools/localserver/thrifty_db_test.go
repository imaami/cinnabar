package main

import (
	"io/fs"
	"log/slog"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/df-mc/dragonfly/server"
	"github.com/df-mc/dragonfly/server/block"
	"github.com/df-mc/dragonfly/server/block/cube"
	"github.com/df-mc/dragonfly/server/entity"
	"github.com/df-mc/dragonfly/server/item"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/df-mc/dragonfly/server/world/mcdb"
	"github.com/go-gl/mathgl/mgl64"
	"github.com/google/uuid"
)

// thriftyWorld opens a world of hills in dir that is saved only when told to.
func thriftyWorld(t *testing.T, dir string) *world.World {
	t.Helper()
	db, err := mcdb.Open(dir)
	if err != nil {
		t.Fatal(err)
	}
	conf := server.Config{WorldProvider: db}
	settings{generator: "hills"}.configureHillsGenerator(&conf)
	writeSparingly(&conf, slog.New(slog.DiscardHandler))
	w := world.Config{
		Synchronous: true, Dim: world.Overworld, Entities: entity.DefaultRegistry, RandomTickSpeed: -1,
		Provider: conf.WorldProvider, Generator: conf.Generator(world.Overworld),
	}.New()
	t.Cleanup(func() { _ = w.Close() })
	return w
}

// runIn runs a function in the world and waits for it.
func runIn(t *testing.T, w *world.World, do func(tx *world.Tx)) {
	t.Helper()
	if err := w.Do(do).Wait(t.Context()); err != nil {
		t.Fatal(err)
	}
}

// bytesIn counts what the files in dir hold.
func bytesIn(t *testing.T, dir string) (size int64) {
	t.Helper()
	if err := filepath.WalkDir(dir, func(_ string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		info, err := entry.Info()
		size += info.Size()
		return err
	}); err != nil {
		t.Fatal(err)
	}
	return size
}

// afterPowerCut reads a column from what the disk holds at this moment.
func afterPowerCut(t *testing.T, dir string, read func(tx *world.Tx)) {
	t.Helper()
	cut := filepath.Join(t.TempDir(), "world")
	if err := os.CopyFS(cut, os.DirFS(dir)); err != nil {
		t.Fatal(err)
	}
	db, err := mcdb.Open(cut)
	if err != nil {
		t.Fatal(err)
	}
	w := world.Config{Synchronous: true, Provider: db, Entities: entity.DefaultRegistry, RandomTickSpeed: -1}.New()
	defer w.Close()
	runIn(t, w, read)
}

// A save that writes everything again makes a console that runs from the same stick stand still.
func TestSavesWriteOnlyWhatChanged(t *testing.T) {
	dir := t.TempDir()
	w := thriftyWorld(t, dir)
	chest := cube.Pos{3, 100, 3}
	steps := []struct {
		name   string
		do     func(tx *world.Tx)
		writes bool
	}{
		{"nothing since it was generated", func(tx *world.Tx) { tx.Block(cube.Pos{20, 64, 20}) }, false},
		{"a block", func(tx *world.Tx) { tx.SetBlock(cube.Pos{1, 100, 1}, block.Diamond{}, nil) }, true},
		{"nothing since a block", func(*world.Tx) {}, false},
		{"a chest", func(tx *world.Tx) { tx.SetBlock(chest, block.NewChest(), nil) }, true},
		{"nothing since a chest", func(*world.Tx) {}, false},
		{"what is in the chest", func(tx *world.Tx) {
			if _, err := tx.Block(chest).(block.Chest).Inventory(tx, chest).AddItem(item.NewStack(item.Diamond{}, 3)); err != nil {
				t.Error(err)
			}
		}, true},
		{"nothing since the chest was filled", func(*world.Tx) {}, false},
		{"a player who stands there", func(tx *world.Tx) { tx.AddEntity(alexAt(mgl64.Vec3{8, 200, 8})) }, false},
	}
	for _, step := range steps {
		runIn(t, w, step.do)
		before := bytesIn(t, dir)
		w.Save()
		if wrote := bytesIn(t, dir) - before; (wrote != 0) != step.writes {
			t.Errorf("%s: the save wrote %d bytes", step.name, wrote)
		}
	}
	afterPowerCut(t, dir, func(tx *world.Tx) {
		if got := tx.Block(cube.Pos{1, 100, 1}); got != (block.Diamond{}) {
			t.Errorf("the disk has %#v for the block", got)
		}
		stored, ok := tx.Block(chest).(block.Chest)
		if !ok || !stored.Inventory(tx, chest).ContainsItem(item.NewStack(item.Diamond{}, 3)) {
			t.Error("the disk lacks what is in the chest")
		}
	})
}

// alexAt returns a new handle of always the same player.
func alexAt(pos mgl64.Vec3) *world.EntityHandle {
	return world.EntitySpawnOpts{Position: pos, ID: uuid.MustParse("00000000-0000-4000-8000-000000000001")}.
		New(player.Type, player.Config{Name: "Alex", Position: pos, GameMode: world.GameModeCreative})
}

// The player stands in one column when the power goes and in another one later.
func TestLandKeepsWhatLiesWhereAPlayerStoodInAPowerCut(t *testing.T) {
	start := t.TempDir()
	here, there := mgl64.Vec3{-1000, 200, 8}, mgl64.Vec3{1000, 200, 8}
	w := thriftyWorld(t, start)
	runIn(t, w, func(tx *world.Tx) {
		tx.AddEntity(entity.NewItem(world.EntitySpawnOpts{Position: here}, item.NewStack(item.Diamond{}, 1)))
		tx.AddEntity(alexAt(here))
	})
	w.Save()

	dir := filepath.Join(t.TempDir(), "world")
	if err := os.CopyFS(dir, os.DirFS(start)); err != nil {
		t.Fatal(err)
	}
	w = thriftyWorld(t, dir)
	alex := alexAt(there)
	runIn(t, w, func(tx *world.Tx) { tx.AddEntity(alex) })
	w.Save()
	runIn(t, w, func(tx *world.Tx) { e, _ := alex.Entity(tx); tx.RemoveEntity(e) })
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}

	if got := entitiesAt(t, dir, world.ChunkPos{-63, 0}); !slices.Equal(got, []string{entity.ItemType.EncodeEntity()}) {
		t.Errorf("where the player stood in the power cut, the land has %q", got)
	}
}

// entitiesAt returns the kinds of entities that a world of the server finds in a column.
func entitiesAt(t *testing.T, dir string, pos world.ChunkPos) (kinds []string) {
	t.Helper()
	db, err := mcdb.Open(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	conf := server.Config{WorldProvider: db}
	writeSparingly(&conf, slog.New(slog.DiscardHandler))
	col, err := conf.WorldProvider.LoadColumn(pos, world.Overworld)
	if err != nil {
		t.Fatal(err)
	}
	for _, e := range col.Entities {
		kinds = append(kinds, e.Data["identifier"].(string))
	}
	return kinds
}

// Worlds saved by earlier versions hold the player in every column where a save met them.
func TestPlayersInTheLandOfOldWorldsAreForgotten(t *testing.T) {
	dir := t.TempDir()
	db, err := mcdb.Open(dir)
	if err != nil {
		t.Fatal(err)
	}
	w := world.Config{Synchronous: true, Provider: db, Entities: entity.DefaultRegistry, RandomTickSpeed: -1}.New()
	runIn(t, w, func(tx *world.Tx) {
		tx.AddEntity(entity.NewItem(world.EntitySpawnOpts{Position: mgl64.Vec3{8, 20, 8}}, item.NewStack(item.Diamond{}, 1)))
		tx.AddEntity(alexAt(mgl64.Vec3{8, 20, 8}))
	})
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	if got := entitiesAt(t, dir, world.ChunkPos{0, 0}); !slices.Equal(got, []string{entity.ItemType.EncodeEntity()}) {
		t.Errorf("the land has %q", got)
	}
}

func TestGeneratedLandIsStoredBeforeAnySave(t *testing.T) {
	dir := t.TempDir()
	w := thriftyWorld(t, dir)
	ground := cube.Pos{5, 0, 5}
	var generated world.Block
	runIn(t, w, func(tx *world.Tx) {
		ground[1] = tx.HighestBlock(ground[0], ground[2])
		generated = tx.Block(ground)
	})
	afterPowerCut(t, dir, func(tx *world.Tx) {
		if got := tx.Block(ground); got != generated || got == (block.Air{}) {
			t.Errorf("the disk has %#v where %#v was generated", got, generated)
		}
	})
}

// Two minutes of land left behind overrun the memory limit of a console's server, which then does
// little but collect garbage.
func TestLowMemoryServersForgetLandWithinSeconds(t *testing.T) {
	dir := t.TempDir()
	log := slog.New(slog.DiscardHandler)
	s := settings{dir: dir, addr: "127.0.0.1:0", lowMemory: true}
	conf, err := s.serverConfig(s.userConfig(), log)
	if err != nil {
		t.Fatal(err)
	}
	if conf.ChunkUnloadInterval <= 0 || conf.ChunkUnloadInterval > 15*time.Second {
		t.Errorf("land out of sight stays for %v", conf.ChunkUnloadInterval)
	}
	const name = "small"
	set := conf.WorldProvider.Settings()
	set.Name = name
	conf.WorldProvider.SaveSettings(set)
	for _, closer := range []interface{ Close() error }{conf.WorldProvider, conf.PlayerProvider} {
		if err := closer.Close(); err != nil {
			t.Fatal(err)
		}
	}

	s.lowMemory = false
	if conf, err = s.serverConfig(s.userConfig(), log); err != nil {
		t.Fatal(err)
	}
	defer conf.WorldProvider.Close()
	defer conf.PlayerProvider.Close()
	if got := conf.WorldProvider.Settings().Name; got != name {
		t.Errorf("without the low memory mode, the same world is called %q", got)
	}
}
