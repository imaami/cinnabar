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
`meshing`, `client-world`, `gameplay`, `sim`, `player-state`, `inventory`, `assets`,
`render-model`, `semantic-input`, `protocol`, `protocol-ids`, `bridge`) alongside static pure-Go
ARM32 `bedrock-core` and `bedrock-local-server` binaries. Its native GLES 3.0 renderer draws the
sky dome, sun/moon/stars, drifting clouds, terrain chunks (16-byte cube vertices and 24-byte
model/liquid vertices with `GL_MAX_ARRAY_TEXTURE_LAYERS` sharding), block selection outlines,
mining cracks, dropped items, remote actors, first-person held blocks/arm, 2D HUD, pause menu and
paginated Creative Block Picker, with queued SDL2 stereo audio.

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
`.local/assets/compiled/` with `make assets` and want the vanilla block, HUD, icon, atmosphere and
sound carriers copied into `assets/`.

## Install and run on THEA1200

Extract `cinnabar-thea1200/` onto a writable USB drive beside `Pandory/`, open the plain Pandory
Linux terminal (outside XFCE), and run:

```sh
sh run.sh                             # Play a saved local Creative hills world (no Wi-Fi needed)
sh run.sh --game-mode survival        # Play a saved local Survival world
sh run.sh --address 192.0.2.1:19132   # Join a Bedrock server on your LAN/network
sh run.sh --offline                   # Synthetic offline fly-around
sh bench.sh                           # Check and time radii 2, 3 and 5
```

Running `sh run.sh` with no arguments starts a loopback `bedrock-local-server` (`-generator hills
-starter-kit`, saved in `./worlds/default`) and `bedrock-core` with low-memory Go caps
(`GOMEMLIMIT=80MiB` for the server, `64MiB` for core on `< 1.5 GiB` RAM hosts). Press `E` (or
gamepad `Select`/`Y`) for the server-driven Creative Block Picker, `Esc` (or `Start`) for the Game
Menu (switch Creative/Survival, change time of day, Save and Quit), and `F3` for the debug overlay.

`assets/block-physics-v2259.bin` is included in the bundle for exact collision geometry. For full
vanilla textures, sky, item icons, HUD sprites and sound effects, run `make assets` on a desktop
Linux PC and copy these compiled files from `.local/assets/compiled/` into `assets/` beside
`run.sh`:

- `vanilla-v2259.mcbea` (block/terrain textures)
- `vanilla-v1.mcbehud` (HUD hearts, hunger, armor, hotbar)
- `vanilla-v1.mcbeico` (item & block icons)
- `vanilla-v1.mcbeatm` (sun, moon, clouds)
- `vanilla-v1.mcbesnd` (sound bank)
