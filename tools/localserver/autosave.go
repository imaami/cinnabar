package main

import (
	"context"
	"log/slog"
	"time"

	"github.com/df-mc/dragonfly/server"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/world"
)

// autosaver keeps the disk close behind the game, so a console switched off at the wall loses
// little. Dragonfly alone saves players only when they leave.
type autosaver struct {
	srv     *server.Server
	worlds  []*world.World
	players player.Provider
	log     *slog.Logger
	request chan struct{}
}

// saveSoon asks for a save without waiting for it. Requests during a save share the next one.
func (a *autosaver) saveSoon() {
	select {
	case a.request <- struct{}{}:
	default:
	}
}

// start saves every interval and on request until the returned function is called, which waits
// for a save in progress. Providers must stay open until then.
func (a *autosaver) start(interval time.Duration) (stop func()) {
	a.request = make(chan struct{}, 1)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		defer close(done)
		ticker := time.NewTicker(interval)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
			case <-a.request:
			}
			a.save()
		}
	}()
	return func() {
		cancel()
		<-done
	}
}

// save writes every player and world, then flushes them past the kernel's own write delay.
func (a *autosaver) save() {
	if a.players != nil {
		for p := range a.srv.Players(nil) {
			if err := a.players.Save(p.UUID(), p.Data(), p.Tx().World()); err != nil {
				a.log.Error("autosave player: " + err.Error())
			}
		}
	}
	for _, w := range a.worlds {
		w.Save()
	}
	flushDisks()
}
