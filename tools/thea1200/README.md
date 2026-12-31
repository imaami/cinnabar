# THEA1200 graphics test

This standalone test draws three sizes of a synthetic landscape with the
Cinnabar mesher and OpenGL ES 2. It runs locally, without an account, game
files, network access or changes to the console firmware.

## Run the USB build

Extract the ZIP at the root of a writable USB drive. Keep `RELIEF2/`
beside `Pandory/`. The earlier `RELIEF/` can stay in place.

Open the standalone Pandory Linux terminal outside XFCE. The runner tries
`malifb` first when no desktop is active and respects an explicit
`SDL_VIDEODRIVER`. Run the following in the extracted `RELIEF2/` directory.

```sh
sh check.sh
```

The runner writes `RELIEF2-0.txt` in that directory, choosing the next
unused number each time. Keep that file and note whether the TV showed
a moving landscape. Escape stops a visible test. For a quick check with
one verified frame per scene and no timing, run `sh check.sh --smoke`.

## What runs

The script checks the executable and its ELF interpreter separately for
each ARM ABI. A 64-bit kernel can run a 32-bit desktop. One working ABI
is enough. Each graphics attempt starts in a fresh process.

1. **Window** asks SDL2 for a native GLES window.
2. **Pbuffer** runs after a graphics failure. It asks EGL directly for
   the default display and a 640 × 360 offscreen buffer. It waits for
   each draw to finish. No window appears during this pass. The EGL
   driver decides how to connect to the default display.
3. **Copy** runs if the pbuffer works. It reads back each frame and
   displays it through an ordinary SDL2 software window. The GLES
   renderer can still be a GPU. The timings include readback and display.

For a single attempt, run `./armhf/thea1200` or `./arm64/thea1200`
with either `--pbuffer` or `--copy`, or omit both for a native window.
The optional `--smoke` works with any of the three modes.

## Interpret the log

| Result | Meaning |
| --- | --- |
| 0 | A window test passed with no known CPU renderer detected. Check the renderer name and TV output. |
| 1 | No test passed. Check the individual attempts for the failing step. |
| 2 | A window test passed using a recognized CPU renderer. Its timings measure software rendering. |
| 3 | Only offscreen drawing passed. Check the renderer string for that attempt. |
| 130 | The user stopped the test. |

The result summarizes both ABIs. The log also lists available SDL video
drivers, mapped graphics libraries, selected memory counters and device
permissions. A complete run verifies a center pixel before timing up to
240 frames or about three seconds per scene. Mesh generation and buffer
upload are timed separately. The workload excludes textures, streaming,
actors and networking. These numbers cannot predict full client FPS.

## Build and test from the repository root

```sh
cargo test --locked -p thea1200
sh tools/thea1200/tests/runner.sh
cargo run --locked --release -p thea1200 -- --smoke
cargo run --locked --release -p thea1200 -- --pbuffer --smoke
cargo run --locked --release -p thea1200 -- --copy --smoke
```

The ARM builds target `armv7-unknown-linux-gnueabihf` and
`aarch64-unknown-linux-gnu`. Use a matching cross linker and an old
enough glibc sysroot for each target. The executables load the system's
SDL2, EGL and GLES libraries dynamically.
