# Cinnabar THEA1200 port (`cinnabar-thea1200`)

Bevy-free, wgpu-free OpenGL ES 3.0 Bedrock client for THEA1200 running Pandory Linux
(`armv7-unknown-linux-gnueabihf`, Mali-T720 OpenGL ES 3.1, 471 MiB RAM, zero swap).

## Why a dedicated GLES 3.0 host

Hardware probing (`tools/thea1200` on `SDL_VIDEODRIVER=malifb` in the plain Pandory terminal)
confirmed:

- **Display**: `SDL_VIDEODRIVER=malifb` opens a hardware 1280×720 @ 50 Hz Mali fbdev EGL surface
  (`libSDL2-2.0.so.0` + `libmali.so`). X11 on the console lacks EGL, and `winit` has no `malifb`
  backend.
- **GPU**: ARM Mali-T720 OpenGL ES 3.1 (`v1.r14p0-01rel0`) reports `vertex_storage_blocks=0`,
  `fragment_storage_blocks=0`, `GL_EXT/OES_draw_elements_base_vertex=false` and
  `GL_EXT/OES_texture_view=false`. Cinnabar's desktop Bevy/wgpu renderer requires all four.
- **Memory & ABI**: 471 MiB RAM with no swap on 32-bit ARM (`armhf`). `wasmtime` (Cranelift) does
  not target 32-bit ARM.

`cinnabar-thea1200` reuses Cinnabar's Bevy-free domain crates (`client-session`, `chunk-pipeline`,
`meshing`, `client-world`, `client-ui`, `gameplay`, `sim`, `player-state`, `inventory`, `assets`,
`render-model`, `semantic-input`, `particles`, `particle-routing`, `sound-routing`, `protocol`,
`protocol-ids`, `bridge`) alongside static pure-Go ARM32 `bedrock-core` and `bedrock-local-server`
binaries. Its native GLES 3.0 renderer draws the sky dome, sun/moon/stars, drifting clouds, rain,
snow and lightning, terrain chunks (16-byte cube vertices and 24-byte model/liquid vertices with
`GL_MAX_ARRAY_TEXTURE_LAYERS` sharding), block selection outlines, mining cracks, items in the hand
and on the ground, thrown things, particles, remote actors, 2D HUD and pause menu, and mixes the
sounds itself into SDL2's queue. `client-ui` lays out Bedrock's own JSON-UI inventory, crafting and
container screens, as on the desktop, and `gles/screens.rs` draws them. To fit the console's memory,
the client keeps only the definitions and artwork these screens use, and a font without Chinese,
Japanese and Korean characters.

### Memory

Without swap, the system makes room by dropping pages of the running programs' own code, and reads
them from the USB stick again when they are needed. A game that outgrows the console's memory
therefore freezes for seconds at a time, until the kernel kills one of its programs. In an emulation
of the console, a flight through new land settles at about 190 MiB for the client, its two Go
programs and the GPU together. The console's own graphics driver, which the emulation lacks, took
over 100 MiB more: a GPU that draws tile by tile keeps every corner of the frames it still works on.
Measure before and after adding anything that stays in memory, and where possible:

- draw only what the player can see: `session/sight.rs` leaves out caves and land behind hills,
  `mesh_expand/facing.rs` the sides of blocks that face away,
- hand little from the vertex to the fragment shader,
- leave files on the stick with `memory::file`, since the system may drop what it can read again,
- keep pictures only on the GPU once they are uploaded,
- write changing vertices through `gles/ring.rs`, because the driver takes new memory for every
  buffer that is made anew.

Where memory is scarce, the client starts its server with `-low-memory`, which unloads land out of
sight within seconds and keeps the buffers of its database small. With less than 40 MiB to spare,
fog comes closer until there are 80 MiB again (`session/reach.rs`). Should the kernel still kill a
program, `session/out_of_memory.rs` has it take `bedrock-core` before the server, which then saves
the world.

## Run locally on desktop Linux

```sh
# Play a persistent local Creative hills world (requires bedrock-core & bedrock-local-server):
cargo run --locked -p cinnabar-thea1200 -- --core ./bedrock-core --server ./bedrock-local-server

# Offline check (two readbacks, with stale depth forced between frames):
cargo run --locked -p cinnabar-thea1200 -- --offline --smoke

# Interactive offline fly-around (WASD + mouse/gamepad, Escape to release/quit):
cargo run --locked -p cinnabar-thea1200 -- --offline

# Connect to a remote or LAN Bedrock server:
cargo run --locked -p cinnabar-thea1200 -- --address 192.0.2.1:19132 --render-distance 5
```

## Build the ARM32 USB bundle

GitHub Actions builds downloadable `.zip` and `.tar.gz` bundles automatically on pushes to
`thea1200` and via manual `workflow_dispatch` (see `.github/workflows/thea1200.yml`), pinned to
`glibc 2.17` via `cargo-zigbuild` so the binaries load on THEA1200's Pandory Linux userland.

To build locally:

```sh
rustup target add armv7-unknown-linux-gnueabihf
# Recommended: install cargo-zigbuild (includes zig) so glibc stays <= 2.17:
#   pip install cargo-zigbuild
THEA1200_ARCHIVE_DIR=.local/dist/archives bash packaging/thea1200/build-armhf.sh
```

Archives use a clean staging directory. The output folder is updated in place, so earlier
local-only assets and diagnostic logs stay there. Distribute the generated archives.

Set `THEA1200_INCLUDE_LOCAL_CARRIERS=1` for local USB builds if you have already compiled
`.local/assets/compiled/` with `make assets` and want the carriers listed below copied into
`assets/`.

## Install and run on THEA1200

Mount a USB stick that holds Pandory1200 on a Linux PC and run the `install.sh` of a finished build
with the folder the stick is mounted in:

```sh
sh .local/dist/thea1200-armhf/install.sh --list-slots
sh .local/dist/thea1200-armhf/install.sh -s syncterm /media/usb
```

It copies the game to `cinnabar-thea1200/` on the stick, beside `Pandory/`, and adds it to the stick's
menu. On the THEA1200, open the stick, then `Games/`, and start **Minecraft (Cinnabar)**. Quitting
returns to the menu. Run the same command again to update the game: worlds, settings and logs on the
stick stay. Without `-s` it changes nothing.

The slot is needed because the console's menu starts only Amiga software. The `.hdf` start files in
`Pandory/` lead from there to Linux, but only to the programs Pandory knows. So the game takes the
place of one of them: a small launcher stands in for the program, which waits beside it as
`.pandory-orig`, and a copy of the program's start file becomes the menu entry. `--uninstall` puts
the program back. Installing into another slot frees the first. After copying a newer Pandory onto
the stick, run `install.sh` again, since Pandory has brought its own program back.

### Manual launch from the Pandory Linux terminal

You can also run directly from the standalone Pandory Linux terminal (outside XFCE):

```sh
sh run.sh                             # Open the graphical Title Screen & World Picker
sh run.sh --direct                    # Skip Title Screen and launch ./worlds/default
sh run.sh --game-mode survival        # Play a saved local Survival world directly
sh run.sh --address 192.0.2.1:19132   # Join a Bedrock server on your LAN/network
sh run.sh --offline                   # Synthetic offline fly-around
sh bench.sh                           # Check and time radii 2, 3 and 5
```

Running `sh run.sh` with no arguments opens the full-screen GLES 3.0 Title Screen & World Picker
(navigable via mouse with a built-in software cursor, keyboard, or USB gamepad), where you can
launch saved worlds, create new Creative or Survival worlds, or delete worlds with confirmation.
While running on `malifb`, `cinnabar-thea1200` silences Linux `fbcon` console echo (`KD_GRAPHICS` +
raw `termios`, restored on exit/signal/panic) so held movement keys never draw over graphics.
Local worlds start `bedrock-local-server` (`-generator hills -starter-kit`) and `bedrock-core` over
private Unix sockets with low-memory Go caps (`GOMEMLIMIT=48MiB` for the server, `32MiB` for core on
`< 1.5 GiB` RAM hosts). Press `E` for the inventory, `Esc` for the Game Menu and `F3` for the debug
overlay.

Gamepads play too. Those with two sticks have Bedrock's default controls. THEGAMEPAD, which comes
with the console, and others without a second stick have their own:

| | Two sticks | THEGAMEPAD |
| --- | --- | --- |
| Walk | Left stick | Direction pad up, down |
| Look around | Right stick | Direction pad left, right and `Y`, `A` |
| Sprint | Press the left stick | Up twice |
| Jump, and fly with two presses | `A` | `B` |
| Sneak, fly down | `B` | `X` |
| Break, attack | `RT` | `R` |
| Place, use | `LT` | `L` |
| Choose an item | `LB`/`RB` | `Home` held, direction pad left, right |
| Drop an item | D-pad down | `Home` held, direction pad down |
| Inventory | `Y` or `Select` | `Home` |
| Game Menu, and back to the game | `Start` | `Menu` |

Without labels like THEGAMEPAD's, `Select` is its `Home` and `Start` its `Menu`. A gamepad that SDL
does not know gets the mapping most of them have. The log names each one it finds.

The inventory lists every item in Creative, and in Survival the recipes of the 2×2 grid. Crafting
tables, furnaces, chests, barrels, anvils, brewing stands and the like open with Place/Use. In all
of them:

| | Mouse and keyboard | Gamepad |
| --- | --- | --- |
| Take or put down a stack | Left click | `A` |
| Take half, put down one | Right click | `X` |
| Move a stack across | `Shift` + left click | `Y` |
| Choose a slot | Mouse | D-pad or left stick |
| Scroll the list | Wheel | Right stick, or the D-pad past the edge |
| Change tab | Left click | `LB`/`RB` |
| Close | `E` or `Esc` | `B`, `Select` or `Start` |

A sign opens for writing when it is placed and with Place/Use. `Enter` starts the next line. `Esc`,
`B` and a click beside the sign end the writing.

Sleeping in a bed at night brings the morning. `Esc`, `B` and the button on the screen end it early.
Players who die read what killed them and come back with `Respawn`, to the bed they used last or else
to the start of the world. Their things stay where they died.

The world stands still while the Game Menu is open. It switches between Creative and Survival, keeps
it always day (Bedrock's *Always Day*), turns rain and storms off, sets the time of day and the
brightness (50% by default, as in Bedrock), and saves and quits back to the Title Screen. Each world
remembers its mode, *Always Day* and *Rain and Storms* in `worlds/<world>/cinnabar-world.txt`; the
brightness holds for all of them and is kept in `cinnabar-options.txt`.

Now and then it rains, or snows where it is cold. In a thunderstorm lightning strikes, hurts whoever
stands close and sets wood on fire, as in Bedrock.

Worlds are saved every two minutes, whenever the Game Menu opens and on quitting. Open the menu
before switching the console off at the wall, or up to two minutes of play are lost.

`cinnabar.log` beside `run.sh` has the messages of the last start, `cinnabar-before.log` those of the
start before it. They name the game's pauses, what each of them waited for, and after `MemTotal=` how
much of the console's memory was in use. `Driver=` is the graphics driver's part in that. The
kernel's reports on programs that it killed follow at the end.

`worlds/cinnabar-device.json` tells the worlds who the player is. Keep it with them when copying
them to another drive: without it every world greets a new player, at the spawn point with an empty
inventory.

`assets/block-physics-v2259.bin` is included in the bundle for exact collision geometry. For the
inventory screens and full vanilla textures, sky, item icons, HUD sprites and sound effects, run
`make assets` on a desktop Linux PC and copy these compiled files from `.local/assets/compiled/`
into `assets/` beside `run.sh`:

- `vanilla-v2259.mcbea` (block/terrain textures)
- `vanilla-v1.mcbehud` (HUD hearts, hunger, armor, hotbar)
- `vanilla-v1.mcbeico` (item & block icons)
- `vanilla-v1.mcbeben` and `vanilla-v1.mcbeent` (chests, beds, signs, banners, heads, End portals,
  beacon beams and what item frames and campfires hold, all invisible without them, and which items
  look like blocks in the hand)
- `vanilla-v1.mcbeact` (arrows, firework rockets, End crystals, wind charges and experience orbs)
- `vanilla-v1.mcbeatm` (sun, moon, clouds and the colors of fog, without which the Nether is black)
- `vanilla-v1.mcbewth` (rain, snow and the sky of the End)
- `vanilla-v1.mcbept` (pieces of breaking blocks, crumbs, smoke, falling leaves and the sparks of
  portals)
- `vanilla-v1.mcbesnd` and `vanilla-v1.mcbeaud` (the sounds and how each of them is played; without
  both a few made-up sounds stand in)
- `vanilla-v1.mcbeui` and `ui-cinnangles-sans-v1.mcbefont` (inventory, crafting, container and sign
  screens, which do not open without them)
- `vanilla-v1.mcbelang` (names of items and texts of the screens)
- `vanilla-v1.mcbeeqp` (what can be eaten, which is nothing without it, and the armor of the
  player's figure)
- `vanilla-v1.mcbeskn` (skin of the player's figure and arm)
