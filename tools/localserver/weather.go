package main

import (
	"fmt"
	"slices"
	"time"

	"github.com/df-mc/dragonfly/server/cmd"
	"github.com/df-mc/dragonfly/server/world"
)

// weatherCycles lets a held weather change again, as /weather and -weather value.
const weatherCycles = "cycle"

// weatherKinds are the values of /weather and -weather.
var weatherKinds = []string{"clear", "rain", "thunder", weatherCycles}

// parseWeather checks that s is one of weatherKinds.
func parseWeather(s string) error {
	if !slices.Contains(weatherKinds, s) {
		return fmt.Errorf("weather %q is not one of %v", s, weatherKinds)
	}
	return nil
}

// setWeather holds one of weatherKinds in w, so captures stay deterministic, or lets the weather
// change again.
func setWeather(w *world.World, kind string) {
	if kind == weatherCycles {
		w.StartWeatherCycle()
		return
	}
	// Dragonfly only clears thunder while it rains, so rain first to drop any latent thunder flag.
	w.StartRaining(time.Hour)
	if kind != "thunder" {
		w.StopThundering()
	}
	switch kind {
	case "clear":
		w.StopRaining()
	case "thunder":
		w.StartThundering(time.Hour)
	}
	w.StopWeatherCycle()
}

// weatherKind is the /weather argument.
type weatherKind string

func (weatherKind) Type() string { return "WeatherType" }

func (weatherKind) Options(cmd.Source) []string { return weatherKinds }

// weatherSet sets the weather or restarts its cycle.
type weatherSet struct {
	Kind weatherKind `cmd:"type"`
}

func (w weatherSet) Run(_ cmd.Source, o *cmd.Output, tx *world.Tx) {
	setWeather(tx.World(), string(w.Kind))
	if w.Kind == weatherCycles {
		o.Print("Weather cycle resumed")
		return
	}
	o.Printf("Weather set to %s until the next /weather", w.Kind)
}
