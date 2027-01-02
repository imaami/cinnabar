package main

import (
	"io"
	"testing"

	"github.com/df-mc/dragonfly/server/entity"
	"github.com/df-mc/dragonfly/server/player"
	"github.com/df-mc/dragonfly/server/world"
)

// sky is the weather of a world and whether it changes by itself.
type sky struct{ rain, thunder, cycle bool }

// settings are those of a world whose weather does not end while a test runs.
func (s sky) settings() *world.Settings {
	const ticks = 100_000
	return &world.Settings{
		Raining: s.rain, RainTime: ticks, Thundering: s.thunder, ThunderTime: ticks, WeatherCycle: s.cycle,
	}
}

func skyOf(s *world.Settings) sky {
	s.Lock()
	defer s.Unlock()
	return sky{rain: s.Raining, thunder: s.Raining && s.Thundering, cycle: s.WeatherCycle}
}

// worldUnder opens a world with the stored weather s, which the returned settings follow.
func worldUnder(t *testing.T, s sky) (*world.World, *world.Settings) {
	t.Helper()
	settings := s.settings()
	w := world.Config{Synchronous: true, Entities: entity.DefaultRegistry, Provider: world.NopProvider{Set: settings}}.New()
	t.Cleanup(func() { _ = w.Close() })
	return w, settings
}

var (
	storm = sky{rain: true, thunder: true, cycle: true}
	held  = map[string]sky{"clear": {}, "rain": {rain: true}, "thunder": {rain: true, thunder: true}}
)

func TestWeatherCommandHoldsAndResumes(t *testing.T) {
	registerChatCommands()
	w, settings := worldUnder(t, storm)
	task := w.Do(func(tx *world.Tx) {
		handle := world.EntitySpawnOpts{}.New(player.Type, player.Config{Name: "tester", GameMode: world.GameModeCreative})
		p := tx.AddEntity(handle).(*player.Player)
		for kind, want := range held {
			runCommand(t, tx, p, "weather", kind)
			if got := skyOf(settings); got != want {
				t.Errorf("/weather %s made the sky %+v, want %+v", kind, got, want)
			}
			runCommand(t, tx, p, "weather", weatherCycles)
			want.cycle = true
			if got := skyOf(settings); got != want {
				t.Errorf("/weather cycle after %s made the sky %+v, want %+v", kind, got, want)
			}
			runCommand(t, tx, p, "weather", "hail") // a refused weather leaves the world alone
			if got := skyOf(settings); got != want {
				t.Errorf("/weather hail made the sky %+v, want %+v", got, want)
			}
		}
	})
	if err := task.Wait(t.Context()); err != nil {
		t.Fatal(err)
	}
}

func TestWeatherFlagAppliesToEveryOpenedWorld(t *testing.T) {
	base := []string{"-dir", "d", "-addr", "127.0.0.1:1"}
	if _, err := parseSettings(append(base, "-weather", "hail"), io.Discard); err == nil {
		t.Fatal("-weather hail accepted")
	}
	open := func(stored sky, args ...string) sky {
		t.Helper()
		s, err := parseSettings(append(base, args...), io.Discard)
		if err != nil {
			t.Fatal(err)
		}
		w, settings := worldUnder(t, stored)
		s.applyTo(w)
		return skyOf(settings)
	}
	for kind, want := range held {
		if got := open(storm, "-weather", kind); got != want {
			t.Errorf("-weather %s left a storm %+v, want %+v", kind, got, want)
		}
	}
	for _, stored := range []sky{{}, {rain: true}, storm} {
		want := stored
		if got := open(stored); got != want {
			t.Errorf("no -weather made %+v of %+v", got, want)
		}
		want.cycle = true
		if got := open(stored, "-weather", weatherCycles); got != want {
			t.Errorf("-weather cycle made %+v of %+v", got, want)
		}
	}
}
