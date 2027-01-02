package main

import (
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/df-mc/dragonfly/server/item"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/player/playerdb"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/google/uuid"
	"github.com/sandertv/gophertunnel/minecraft"
	"github.com/sandertv/gophertunnel/minecraft/protocol"
	"github.com/sandertv/gophertunnel/minecraft/protocol/packet"
)

func TestSurvivalPlayersStartEmptyHanded(t *testing.T) {
	for _, mode := range []world.GameMode{world.GameModeSurvival, world.GameModeAdventure} {
		withPlayer(t, mode, func(_ *world.Tx, p *player.Player) {
			giveStarterKit(p)
			if items := p.Inventory().Items(); len(items) != 0 {
				t.Errorf("mode %v starts with %v", mode, items)
			}
		})
	}
	withPlayer(t, world.GameModeCreative, func(_ *world.Tx, p *player.Player) {
		giveStarterKit(p)
		if items := p.Inventory().Items(); len(items) != 9 {
			t.Errorf("creative starts with %d stacks, want a full hotbar", len(items))
		}
	})
}

// daylightRule waits for the server to tell conn whether the daylight cycle runs.
func daylightRule(t *testing.T, conn *minecraft.Conn) bool {
	t.Helper()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	for {
		pk, err := conn.ReadPacket()
		if err != nil {
			t.Fatalf("no daylight rule reached the client: %v", err)
		}
		rules, ok := pk.(*packet.GameRulesChanged)
		if !ok {
			continue
		}
		for _, rule := range rules.GameRules {
			if rule.Name == "dodaylightcycle" {
				return rule.Value.(bool)
			}
		}
	}
}

// A client advances the clock itself, so one that is not told the cycle is stopped sees night
// fall over a server where it is always noon.
func TestJoiningClientLearnsThatTimeIsFrozen(t *testing.T) {
	s := startUnixServer(t, filepath.Join(t.TempDir(), "world"), "-time", "noon")
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	conn := s.join(ctx)
	if got := conn.GameData().Time; got != int64(namedTimes["noon"]) {
		t.Errorf("joined at time %d, want noon", got)
	}
	if daylightRule(t, conn) {
		t.Error("the client was told that the frozen cycle runs")
	}
}

func TestTimeFlagResumesAStoredFreeze(t *testing.T) {
	w := world.Config{Synchronous: true}.New()
	t.Cleanup(func() { _ = w.Close() })
	freezeTime(w, namedTimes["noon"])
	s := settings{gameMode: "survival", diff: "normal", timeOfDay: timeCycles}
	s.applyTo(w)
	if !w.TimeCycle() {
		t.Fatal("-time cycle left the world frozen")
	}
}

// A console is switched off at the wall: what the disk holds then is all that is left.
func TestPauseSavesProgressBeforeThePowerGoes(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "world")
	s := startUnixServer(t, dir, "-game-mode", "creative", "-autosave", "1h")
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	conn := s.join(ctx)
	id := uuid.MustParse(conn.IdentityData().Identity)
	if err := conn.WritePacket(&packet.CommandRequest{
		CommandLine:   "/give minecraft:diamond 5",
		CommandOrigin: protocol.CommandOrigin{Origin: protocol.CommandOriginPlayer, UUID: id},
	}); err != nil {
		t.Fatal(err)
	}
	if err := conn.Flush(); err != nil {
		t.Fatal(err)
	}
	for diamonds := 0; diamonds != 5; {
		pk, err := conn.ReadPacket()
		if err != nil {
			t.Fatalf("the server never gave the diamonds: %v", err)
		}
		if slot, ok := pk.(*packet.InventorySlot); ok && slot.NewItem.Stack.Count == 5 {
			diamonds = 5
		}
	}
	s.control("pause")

	for {
		cut := filepath.Join(t.TempDir(), "after-power-cut")
		if err := os.CopyFS(cut, os.DirFS(filepath.Join(dir, "players"))); err == nil && savedCount(t, cut, id, "minecraft:diamond") == 5 {
			break
		}
		select {
		case <-ctx.Done():
			t.Fatal("pausing did not save the player")
		case <-time.After(20 * time.Millisecond):
		}
	}
}

// savedCount reads how many of an item the player database in dir holds for a player.
func savedCount(t *testing.T, dir string, id uuid.UUID, name string) (count int) {
	t.Helper()
	db, err := playerdb.NewProvider(dir)
	if err != nil {
		return 0
	}
	defer db.Close()
	w := world.Config{Synchronous: true}.New()
	defer w.Close()
	data, _, err := db.Load(id, func(world.Dimension) *world.World { return w })
	if err != nil {
		return 0
	}
	want, _ := world.ItemByName(name, 0)
	for _, stack := range data.Inventory.Items() {
		if stack.Comparable(item.NewStack(want, 1)) {
			count += stack.Count()
		}
	}
	return count
}
