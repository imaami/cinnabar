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
`render-model`, `semantic-input`, `protocol`, `bridge`) and the pure-Go ARM32 `bedrock-core`
binary, paired with a native GLES 3.0 terrain renderer that expands packed chunks into compact
16-byte vertices for cube-only sub-chunks. Sub-chunks with models or liquids keep their 24-byte
vertices for fractional positions and UVs. Texture array pages split at `GL_MAX_ARRAY_TEXTURE_LAYERS`.

## Run locally on desktop Linux

```sh
# Offline check (two readbacks, with stale depth forced between frames):
cargo run --locked -p cinnabar-thea1200 -- --offline --smoke

# Interactive offline fly-around (WASD + mouse/gamepad, Escape to release/quit):
cargo run --locked -p cinnabar-thea1200 -- --offline

# Connect to a Bedrock server (requires sibling bedrock-core and compiled assets):
cargo run --locked -p cinnabar-thea1200 -- --address 127.0.0.1:19132 --render-distance 5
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
`.local/assets/compiled/vanilla-v2259.mcbea` with `make assets` and want it copied into `assets/`.

## Install and run on THEA1200

Extract `cinnabar-thea1200/` onto a writable USB drive beside `Pandory/`, open the plain Pandory
Linux terminal (outside XFCE), and run:

```sh
sh bench.sh
sh run.sh --offline --smoke
sh run.sh --offline --benchmark
sh run.sh --offline
sh run.sh --address 192.0.2.1:19132
```

`sh bench.sh` runs the offline checks at radii 2, 3 and 5 and writes `CINNABAR-0.txt` or the
next available number. Use your own server address in the last command. The offline benchmark first verifies two
frames. It then sweeps the camera for 150 frames through the client renderer, recording total
frame and SDL swap durations separately. Both timings are CPU wall time and include driver
waits. No per-frame readbacks run during timing. The offline world has a five-chunk radius
limit and excludes networking, physics and live terrain streaming.

`assets/block-physics-v2259.bin` is included in the bundle for exact collision geometry. To use
full vanilla textures on live servers, copy `vanilla-v2259.mcbea` (compiled on a desktop checkout
via `make assets`) into `assets/`.
