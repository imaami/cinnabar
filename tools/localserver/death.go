package main

import (
	"github.com/df-mc/dragonfly/server/block"
	"github.com/df-mc/dragonfly/server/entity"
	"github.com/df-mc/dragonfly/server/entity/effect"
	"github.com/df-mc/dragonfly/server/item/enchantment"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/world"
	"github.com/sandertv/gophertunnel/minecraft/protocol/packet"
)

// HandleDeath tells the client what its death screen says, which Dragonfly never does.
func (h *localPlayerHandler) HandleDeath(p *player.Player, src world.DamageSource, _ *bool) {
	if h.conn != nil {
		// A connection that fails here also ends the session that reads from it.
		_ = h.conn.WritePacket(deathInfo(p.Name(), src))
	}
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
