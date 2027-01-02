package main

import (
	"slices"
	"testing"

	"github.com/df-mc/dragonfly/server/block"
	"github.com/df-mc/dragonfly/server/entity"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/session"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/go-gl/mathgl/mgl32"
	"github.com/go-gl/mathgl/mgl64"
	"github.com/sandertv/gophertunnel/minecraft/protocol/packet"
)

// deathConn hands the player's input to the server and keeps what it says about deaths.
type deathConn struct {
	session.Conn
	deaths []*packet.DeathInfo
}

func (*deathConn) ReadPacket() (packet.Packet, error) { return flightInput(mgl32.Vec2{}, 0), nil }

func (c *deathConn) WritePacket(pk packet.Packet) error {
	if info, ok := pk.(*packet.DeathInfo); ok {
		c.deaths = append(c.deaths, info)
	}
	return nil
}

// The screen of a dead player names what killed them in the words of the game.
func TestDeathScreenNamesTheCause(t *testing.T) {
	w := world.Config{Synchronous: true, Entities: entity.DefaultRegistry}.New()
	t.Cleanup(func() { _ = w.Close() })
	handle := world.EntitySpawnOpts{}.New(player.Type, player.Config{Name: "Alex", GameMode: world.GameModeSurvival})
	conn := &deathConn{}
	wrapped := &flySpeedConn{Conn: conn, handle: handle}
	in := func(f func(tx *world.Tx, p *player.Player)) {
		t.Helper()
		if err := handle.Do(func(tx *world.Tx, e world.Entity) { f(tx, e.(*player.Player)) }).Err(); err != nil {
			t.Fatal(err)
		}
	}
	if err := w.Do(func(tx *world.Tx) {
		tx.AddEntity(handle).(*player.Player).Handle(&localPlayerHandler{})
	}).Err(); err != nil {
		t.Fatal(err)
	}
	// The second input applies the first one.
	for range 2 {
		if _, err := wrapped.ReadPacket(); err != nil {
			t.Fatal(err)
		}
	}
	in(func(_ *world.Tx, p *player.Player) { p.Hurt(1, entity.FallDamageSource{}) })
	if len(conn.deaths) != 0 {
		t.Fatalf("a scratch is no death: %+v", conn.deaths[0])
	}
	in(func(_ *world.Tx, p *player.Player) { p.Hurt(1000, block.LavaDamageSource{}) })
	if len(conn.deaths) != 1 {
		t.Fatalf("the client heard of %d deaths, want 1", len(conn.deaths))
	}
	if got := conn.deaths[0]; got.Cause != "death.attack.lava" || !slices.Equal(got.Messages, []string{"Alex"}) {
		t.Errorf("the client was told %+v", got)
	}
}

func TestDeathMessagesFollowTheirCause(t *testing.T) {
	w := world.Config{Synchronous: true, Entities: entity.DefaultRegistry}.New()
	t.Cleanup(func() { _ = w.Close() })
	if err := w.Do(func(tx *world.Tx) {
		friend := tx.AddEntity(world.EntitySpawnOpts{}.New(player.Type, player.Config{Name: "Kim"}))
		arrow := tx.AddEntity(entity.NewArrow(world.EntitySpawnOpts{Position: mgl64.Vec3{0, 9, 0}}, friend))
		for _, death := range []struct {
			src      world.DamageSource
			key      string
			messages []string
		}{
			{entity.FallDamageSource{}, "death.fell.accident.generic", []string{"Alex"}},
			{entity.DrowningDamageSource{}, "death.attack.drown", []string{"Alex"}},
			{player.StarvationDamageSource{}, "death.attack.starve", []string{"Alex"}},
			{block.DamageSource{Block: block.Cactus{}}, "death.attack.cactus", []string{"Alex"}},
			{block.DamageSource{Block: block.Anvil{}}, "death.attack.anvil", []string{"Alex"}},
			{block.DamageSource{Block: block.Sand{}}, "death.attack.fallingBlock", []string{"Alex"}},
			{entity.AttackDamageSource{Attacker: friend}, "death.attack.player", []string{"Alex", "Kim"}},
			{entity.ProjectileDamageSource{Projectile: arrow, Owner: friend}, "death.attack.arrow", []string{"Alex", "Kim"}},
			{entity.ProjectileDamageSource{Projectile: arrow}, "death.attack.generic", []string{"Alex"}},
			{nil, "death.attack.generic", []string{"Alex"}},
		} {
			got := deathInfo("Alex", death.src)
			if got.Cause != death.key || !slices.Equal(got.Messages, death.messages) {
				t.Errorf("%T: got %+v, want %s %v", death.src, got, death.key, death.messages)
			}
		}
	}).Err(); err != nil {
		t.Fatal(err)
	}
}
