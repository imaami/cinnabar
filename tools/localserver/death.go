package main

import (
	"strings"

	"github.com/df-mc/dragonfly/server/block"
	"github.com/df-mc/dragonfly/server/entity"
	"github.com/df-mc/dragonfly/server/entity/effect"
	"github.com/df-mc/dragonfly/server/item/enchantment"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/go-gl/mathgl/mgl64"
	"github.com/sandertv/gophertunnel/minecraft/protocol/packet"
)

// bedGone is the text for players whose bed is no longer there.
const bedGone = "%tile.bed.notValid"

// HandleDeath tells the client what its death screen says, which Dragonfly never does.
func (h *localPlayerHandler) HandleDeath(p *player.Player, src world.DamageSource, _ *bool) {
	if h.conn != nil {
		// A connection that fails here also ends the session that reads from it.
		_ = h.conn.WritePacket(deathInfo(p.Name(), src))
	}
}

// HandleRespawn sends players back to the bed they used last, wherever they died. Dragonfly looks for
// it only where they died, and calls a bed in another dimension gone.
func (h *localPlayerHandler) HandleRespawn(p *player.Player, pos *mgl64.Vec3, w **world.World) {
	if h.fog != nil {
		h.fog.respawn(p, pos, w)
		return
	}
	id, home := p.UUID(), *w
	// The player arrives in a later transaction, which reads pos anew.
	home.Do(func(tx *world.Tx) {
		spawn := home.PlayerSpawn(id)
		if bed, ok := tx.Block(spawn).(block.Bed); ok && bed.CanRespawnOn() {
			if beside, ok := bed.SafeSpawn(spawn, tx); ok {
				*pos = beside.Vec3Middle()
				return
			}
		}
		if spawn != home.Spawn() && h.conn != nil {
			_ = h.conn.WritePacket(&packet.Text{TextType: packet.TextTypeTranslation, NeedsTranslation: true, Message: bedGone})
		}
	})
}

// WritePacket holds back what Dragonfly says about beds. HandleRespawn says it when it is true.
func (c *flySpeedConn) WritePacket(pk packet.Packet) error {
	if text, ok := pk.(*packet.Text); ok && strings.HasSuffix(text.Message, bedGone) {
		return nil
	}
	return c.Conn.WritePacket(pk)
}

// deathInfo is the death of the player called name through src: a text of the game's own language
// files and the names that go into it.
func deathInfo(name string, src world.DamageSource) *packet.DeathInfo {
	cause, killer := "attack.generic", world.Entity(nil)
	switch src := src.(type) {
	case entity.FallDamageSource:
		cause = "fell.accident.generic"
	case entity.VoidDamageSource:
		cause = "attack.outOfWorld"
	case entity.SuffocationDamageSource:
		cause = "attack.inWall"
	case entity.DrowningDamageSource:
		cause = "attack.drown"
	case entity.GlideDamageSource:
		cause = "attack.flyIntoWall"
	case entity.LightningDamageSource:
		cause = "attack.lightningBolt"
	case entity.ExplosionDamageSource:
		cause = "attack.explosion"
	case player.StarvationDamageSource:
		cause = "attack.starve"
	case effect.InstantDamageSource, effect.PoisonDamageSource:
		cause = "attack.magic"
	case effect.WitherDamageSource:
		cause = "attack.wither"
	case block.FireDamageSource:
		cause = "attack.onFire"
	case block.LavaDamageSource:
		cause = "attack.lava"
	case block.MagmaDamageSource:
		cause = "attack.magma"
	case block.DamageSource:
		cause = blockDeath(src.Block)
	case entity.AttackDamageSource:
		cause, killer = "attack.player", src.Attacker
	case enchantment.ThornsDamageSource:
		cause, killer = "attack.thorns", src.Owner
	case entity.ProjectileDamageSource:
		cause, killer = "attack.thrown", src.Owner
		if src.Projectile != nil && src.Projectile.H().Type() == entity.ArrowType {
			cause = "attack.arrow"
		}
	}
	info := &packet.DeathInfo{Cause: "death." + cause, Messages: []string{name}}
	switch src.(type) {
	case entity.AttackDamageSource, enchantment.ThornsDamageSource, entity.ProjectileDamageSource:
		// These texts name the killer, who can only be another player here.
		if killer, ok := killer.(*player.Player); ok {
			info.Messages = append(info.Messages, killer.Name())
		} else {
			info.Cause = "death.attack.generic"
		}
	}
	return info
}

// blockDeath is the text for a death through b, which either stands there or fell.
func blockDeath(b world.Block) string {
	switch b.(type) {
	case block.Cactus:
		return "attack.cactus"
	case block.SweetBerryBush:
		return "attack.sweetBerry"
	case block.Anvil:
		return "attack.anvil"
	}
	return "attack.fallingBlock"
}
