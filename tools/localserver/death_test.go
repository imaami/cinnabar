package main

import (
	"log/slog"
	"slices"
	"testing"

	"github.com/df-mc/dragonfly/server/block"
	"github.com/df-mc/dragonfly/server/block/cube"
	"github.com/df-mc/dragonfly/server/entity"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/player/skin"
	"github.com/df-mc/dragonfly/server/session"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/df-mc/dragonfly/server/world/mcdb"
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

// textConn is a client that passes on the texts it gets.
type textConn struct {
	discardConn
	texts chan string
}

func (c textConn) WritePacket(pk packet.Packet) error {
	if text, ok := pk.(*packet.Text); ok {
		c.texts <- text.Message
	}
	return nil
}

// The dead come back to the bed they used last from every dimension, and hear when it is gone.
func TestTheDeadComeBackToTheirBed(t *testing.T) {
	world.DefaultBlockRegistry.Finalize() // a new session encodes items by block ID
	start, foot := cube.Pos{40, 20, 40}, cube.Pos{3, 10, 3}
	head := foot.Side(cube.FaceNorth)
	for _, test := range []struct {
		name         string
		died         world.Dimension
		slept, gone  bool
		besideBed    bool
		wantedNotice []string
	}{
		{name: "near the bed", died: world.Overworld, slept: true, besideBed: true},
		{name: "in the Nether", died: world.Nether, slept: true, besideBed: true},
		{name: "without the bed", died: world.Overworld, slept: true, gone: true, wantedNotice: []string{"%tile.bed.notValid"}},
		{name: "in the Nether without the bed", died: world.Nether, slept: true, gone: true, wantedNotice: []string{"%tile.bed.notValid"}},
		{name: "before any sleep", died: world.Overworld},
		{name: "in the Nether before any sleep", died: world.Nether},
	} {
		t.Run(test.name, func(t *testing.T) {
			db, err := mcdb.Open(t.TempDir())
			if err != nil {
				t.Fatal(err)
			}
			var overworld *world.World
			conf := world.Config{Provider: db, Entities: entity.DefaultRegistry, PortalDestination: func(world.Dimension) *world.World { return overworld }}
			overworld = conf.New()
			conf.Dim = world.Nether
			nether := conf.New()
			t.Cleanup(func() { _, _ = nether.Close(), overworld.Close() })
			overworld.SetSpawn(start)

			client := textConn{texts: make(chan string, 16)}
			s := session.Config{
				Log:        slog.New(slog.DiscardHandler),
				HandleStop: func(*world.Tx, session.Controllable) {},
			}.New(&flySpeedConn{Conn: client})
			handle := world.EntitySpawnOpts{Position: mgl64.Vec3{0, 30, 0}}.New(player.Type, player.Config{Name: "Alex", GameMode: world.GameModeSurvival, Session: s})
			s.SetHandle(handle, skin.Skin{})
			in := func(w *world.World, f func(tx *world.Tx)) {
				t.Helper()
				task := w.Do(f)
				<-task.Done()
				if err := task.Err(); err != nil {
					t.Fatal(err)
				}
			}
			in(overworld, func(tx *world.Tx) {
				for x := range 7 {
					for z := range 7 {
						tx.SetBlock(cube.Pos{x, 9, z}, block.Stone{}, nil)
					}
				}
				if !test.gone {
					tx.SetBlock(head, block.Bed{Facing: cube.North, Head: true}, nil)
					tx.SetBlock(foot, block.Bed{Facing: cube.North}, nil)
				}
			})
			if test.slept {
				overworld.SetPlayerSpawn(handle.UUID(), head)
			}
			place := overworld
			if test.died == world.Nether {
				place = nether
			}
			in(place, func(tx *world.Tx) {
				p := tx.AddEntity(handle).(*player.Player)
				p.Handle(&localPlayerHandler{conn: client})
				p.Hurt(1000, entity.VoidDamageSource{})
				p.Respawn()
			})
			in(overworld, func(tx *world.Tx) {
				e, _ := handle.Entity(tx)
				p, ok := e.(*player.Player)
				if !ok {
					t.Error("the player is not back in the Overworld")
					close(client.texts)
					return
				}
				// The session never spawned, so it must close without a world.
				defer s.Close(nil, p)
				defer p.Message("end")
				want := start.Vec3Middle()
				if test.besideBed {
					want = head.Vec3Middle()
				}
				if got := p.Position(); got.Sub(want).Len() > 2.5 {
					t.Errorf("came back at %v, want %v", got, want)
				}
			})
			var notices []string
			for text := range client.texts {
				if text == "end" {
					break
				}
				notices = append(notices, text)
			}
			if !slices.Equal(notices, test.wantedNotice) {
				t.Errorf("was told %q, want %q", notices, test.wantedNotice)
			}
		})
	}
}
