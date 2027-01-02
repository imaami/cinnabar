#!/usr/bin/env bash
# Cross-compile and stage the THEA1200 ARM32 installable bundle
# (cinnabar-thea1200 + bedrock-core + bedrock-local-server).
set -euo pipefail

repo_root="$(CDPATH='' cd -P -- "$(dirname -- "$0")/../.." && pwd)"
cd "$repo_root"

# shellcheck source=../common/stage-payload.sh
source "$repo_root/packaging/common/stage-payload.sh"

TARGET="${THEA1200_TARGET:-armv7-unknown-linux-gnueabihf}"
GLIBC_VERSION="${THEA1200_GLIBC:-2.17}"
LINKER="${CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER:-arm-linux-gnueabihf-gcc}"
DEST_DIR="${THEA1200_OUT:-.local/dist/thea1200-armhf}"
ARCHIVE_DIR="${THEA1200_ARCHIVE_DIR:-}"
INCLUDE_LOCAL_CARRIERS="${THEA1200_INCLUDE_LOCAL_CARRIERS:-0}"
GO_BIN="${GO:-go}"
CARGO_BIN="${CARGO:-cargo}"
# Every file of `make assets` the client reads. Its tests compare this list with the client's.
CARRIERS=(
    vanilla-v2259.mcbea
    vanilla-v1.mcbehud
    vanilla-v1.mcbeico
    vanilla-v1.mcbeben
    vanilla-v1.mcbeent
    vanilla-v1.mcbeact
    vanilla-v1.mcbeatm
    vanilla-v1.mcbewth
    vanilla-v1.mcbept
    vanilla-v1.mcbesnd
    vanilla-v1.mcbeaud
    vanilla-v1.mcbeui
    vanilla-v1.mcbelang
    vanilla-v1.mcbeeqp
    vanilla-v1.mcbeskn
    ui-cinnangles-sans-v1.mcbefont
)

# Prefer cargo-zigbuild when available so glibc symbols stay pinned to GLIBC_VERSION (default 2.17).
ZIGBUILD="${THEA1200_ZIGBUILD:-auto}"
if [[ "$ZIGBUILD" == "auto" ]]; then
    if command -v cargo-zigbuild >/dev/null 2>&1; then
        ZIGBUILD=1
    else
        ZIGBUILD=0
    fi
fi

if ! command -v mksquashfs >/dev/null 2>&1; then
    echo "error: mksquashfs is required to pack the launcher for Pandory (install squashfs-tools)" >&2
    exit 1
fi

VERSION="$(version_of)"
COMMIT_FULL="${CINNABAR_BUILD_COMMIT:-$(git rev-parse HEAD 2>/dev/null || printf 'unknown')}"
COMMIT_SHORT="${COMMIT_FULL:0:9}"

# Stage only this build's artifacts. Never delete caller-owned output trees
# or archive files left there by previous runs.
stage_parent="$(mktemp -d)"
trap 'rm -rf -- "$stage_parent"' EXIT
OUT_DIR="$stage_parent/cinnabar-thea1200"
mkdir "$OUT_DIR"

echo "Building static ARM32 bedrock-core (GOARCH=arm GOARM=7)..."
core_ldflags="$(CINNABAR_BUILD_COMMIT="$COMMIT_FULL" bash "$repo_root/packaging/common/core-ldflags.sh")"
CGO_ENABLED=0 GOOS=linux GOARCH=arm GOARM=7 \
    "$GO_BIN" build -trimpath -ldflags "-s -w ${core_ldflags}" \
    -o "$OUT_DIR/bedrock-core" ./core/cmd/bedrock-core

echo "Building static ARM32 bedrock-local-server (GOARCH=arm GOARM=7)..."
(
    cd "$repo_root/tools/localserver"
    GOWORK=off CGO_ENABLED=0 GOOS=linux GOARCH=arm GOARM=7 \
        "$GO_BIN" build -trimpath -ldflags "-s -w" \
        -o "$OUT_DIR/bedrock-local-server" .
)

export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-symbols}"

if [[ "$ZIGBUILD" == "1" ]]; then
    ZIG_TARGET="${TARGET}.${GLIBC_VERSION}"
    echo "Building stripped ARM32 cinnabar-thea1200 via cargo-zigbuild ($ZIG_TARGET)..."
    "$CARGO_BIN" zigbuild --release --locked --target "$ZIG_TARGET" -p cinnabar-thea1200
else
    echo "Building stripped ARM32 cinnabar-thea1200 ($TARGET, linker=$LINKER)..."
    CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER="$LINKER" \
        "$CARGO_BIN" build --release --locked --target "$TARGET" -p cinnabar-thea1200
fi

install -m 0755 "target/$TARGET/release/cinnabar-thea1200" "$OUT_DIR/cinnabar-thea1200"

# Verify ELF architecture and, when using zigbuild or THEA1200_MAX_GLIBC, enforce the glibc ceiling.
MAX_GLIBC="${THEA1200_MAX_GLIBC:-}"
if [[ -z "$MAX_GLIBC" && "$ZIGBUILD" == "1" ]]; then
    MAX_GLIBC="$GLIBC_VERSION"
fi
if command -v readelf >/dev/null 2>&1; then
    for bin in "$OUT_DIR/cinnabar-thea1200" "$OUT_DIR/bedrock-core" "$OUT_DIR/bedrock-local-server"; do
        hdr="$(readelf -h "$bin")"
        if ! grep -q 'Class:[[:space:]]*ELF32' <<<"$hdr" || ! grep -q 'Machine:[[:space:]]*ARM' <<<"$hdr"; then
            echo "error: $bin is not an ELF32 ARM executable" >&2
            exit 1
        fi
    done
    if [[ -n "$MAX_GLIBC" ]]; then
        readelf --version-info "$OUT_DIR/cinnabar-thea1200" | python3 -c '
import re, sys
limit = tuple(int(p) for p in sys.argv[1].split("."))
seen = sorted({
    tuple(int(p) for p in m.group(1).split("."))
    for m in re.finditer(r"Name:\s+GLIBC_([0-9]+(?:\.[0-9]+)+)", sys.stdin.read())
})
bad = [v for v in seen if v > limit]
fmt = lambda t: ".".join(str(x) for x in t)
print("cinnabar-thea1200 GLIBC versions:", ", ".join(fmt(v) for v in seen) or "(none)")
if bad:
    sys.exit(f"error: GLIBC versions exceed ceiling {sys.argv[1]}: " + ", ".join(fmt(v) for v in bad))
' "$MAX_GLIBC"
    fi
fi

# Stage shared Cinnabar resources: block-physics-v2259.bin, notices, licenses and open UI font.
stage_shared_resources "$OUT_DIR"

# Opt-in only for local USB testing; CI/distributable artifacts never bundle Mojang game carriers.
if [[ "$INCLUDE_LOCAL_CARRIERS" == "1" ]]; then
    for carrier in "${CARRIERS[@]}"; do
        if [[ -f "$repo_root/.local/assets/compiled/$carrier" ]]; then
            install -m 0644 "$repo_root/.local/assets/compiled/$carrier" "$OUT_DIR/assets/$carrier"
        fi
    done
fi

cat >"$OUT_DIR/run.sh" <<'EOF'
#!/bin/sh
CDPATH='' cd -P -- "$(dirname -- "$0")" || exit 1
if [ -z "${SDL_VIDEODRIVER:-}" ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    export SDL_VIDEODRIVER=malifb
fi
if [ "${SDL_VIDEODRIVER:-}" = "malifb" ] && [ -z "${SDL_AUDIODRIVER:-}" ]; then
    export SDL_AUDIODRIVER=alsa
fi
if [ -z "${SDL_GAMECONTROLLERCONFIG_FILE:-}" ] && [ -r "../gamecontrollerdb.txt" ]; then
    export SDL_GAMECONTROLLERCONFIG_FILE="$PWD/../gamecontrollerdb.txt"
fi

# Belt-and-suspenders tty failsafe: silence console echo and always restore on exit/signal.
saved_tty=""
if [ -t 0 ] && command -v stty >/dev/null 2>&1; then
    saved_tty="$(stty -g 2>/dev/null || true)"
    stty -echo -icanon 2>/dev/null || true
fi
restore_tty() {
    [ -n "$saved_tty" ] && stty "$saved_tty" 2>/dev/null || true
    [ -t 1 ] && printf '\033[?25h' 2>/dev/null || true
}
trap restore_tty EXIT INT TERM

# For the log: whether the kernel can compress memory that runs short, and how much it and the
# graphics driver hold back.
memory_settings() {
    echo "kernel $(uname -r), user $(id -u), swap: $(cat /proc/swaps 2>/dev/null || echo unsupported)"
    echo "zram: $(ls -d /sys/block/zram* 2>/dev/null; grep -hs zram "/lib/modules/$(uname -r)/modules.dep")"
    for file in /proc/sys/vm/min_free_kbytes /proc/sys/vm/overcommit_memory \
        /sys/class/misc/mali0/device/mem_pool*; do
        if [ -r "$file" ]; then echo "$file: $(cat "$file")"; fi
    done
}

# For the log: the kernel's reports on programs that it ended because memory ran out.
memory_victims() {
    dmesg 2>/dev/null | grep -i -A 100 "oom-killer"
}

play() {
    memory_settings
    ./cinnabar-thea1200 "$@"
    rc=$?
    memory_victims
    return "$rc"
}

# Pandory's menu keeps the log itself. See AppRun.
if [ "${CINNABAR_STDOUT:-0}" != "1" ] && [ "${SDL_VIDEODRIVER:-}" = "malifb" ] && [ -t 1 ]; then
    mv -f ./cinnabar.log ./cinnabar-before.log 2>/dev/null || true
    play "$@" >./cinnabar.log 2>&1
else
    play "$@"
fi
EOF
chmod +x "$OUT_DIR/run.sh" "$OUT_DIR/cinnabar-thea1200" "$OUT_DIR/bedrock-core" "$OUT_DIR/bedrock-local-server"

install -m 0755 packaging/thea1200/bench.sh "$OUT_DIR/bench.sh"
install -m 0755 packaging/thea1200/install.sh "$OUT_DIR/install.sh"
# The package that Pandory starts in place of one of its own programs.
mkdir "$stage_parent/launcher"
install -m 0755 packaging/thea1200/AppRun "$stage_parent/launcher/AppRun"
mksquashfs "$stage_parent/launcher" "$OUT_DIR/launcher.app" \
    -comp xz -b 131072 -noappend -all-root -no-progress -quiet
cat >"$OUT_DIR/README.txt" <<EOF
Cinnabar THEA1200 port (armhf / OpenGL ES 3.0 / malifb)
Version: ${VERSION} (${COMMIT_SHORT})

Install or update, on a Linux PC, with the folder where a USB stick that holds
Pandory1200 is mounted:
  sh install.sh --list-slots            List the Pandory programs the game can replace
  sh install.sh -s syncterm /media/usb  Copy the game and let it replace SyncTERM
Then open the stick on the THEA1200 and start Games/Minecraft (Cinnabar).
Updating keeps worlds and settings. With --uninstall, the program comes back.

Manual launch from the standalone Pandory Linux terminal:
  sh run.sh                             Open the graphical Title Screen & World Picker
  sh run.sh --direct                    Skip Title Screen and launch ./worlds/default
  sh run.sh --game-mode survival        Launch a local Survival world directly
  sh run.sh --address 192.0.2.1:19132   Join a Bedrock server on your LAN/network
  sh run.sh --offline                   Explore synthetic terrain without starting a server
  sh bench.sh                           Check and time terrain radii 2, 3 and 5

Controls (keyboard + mouse, or USB gamepad with two sticks):
  WASD / Left Stick         Move        Space / A (double-tap)  Jump / Fly
  Mouse / Right Stick       Look        Left Click / RT         Break / Attack
  Right Click / LT          Place/Use   1-9 / Wheel / LB-RB     Hotbar slot
  E / Select / Y            Inventory   Esc / Start             Game Menu (see below)
  Shift / B                 Sneak       Ctrl / press the stick  Sprint
  Q / D-Pad Down            Drop item   F3                      FPS / coordinates overlay

Controls with THEGAMEPAD, which the Game Menu also shows:
  Up / Down                 Move        Left / Right            Turn
  Y / A                     Look up / down                      B (double-tap)    Jump / Fly
  R                         Break / Attack                      L                 Place/Use
  X                         Sneak       Up (double-tap)         Sprint
  Home                      Inventory   Menu                    Game Menu (see below)
  Home + Left / Right       Hotbar slot                         Home + Down       Drop item
  Other gamepads without a second stick have Select for Home and Start for Menu.

In the inventory, and in chests, furnaces and other blocks opened with Place/Use:
  Left Click / A            Take or put down a stack            Right Click / X   Half or one
  Shift + Click / Y         Move a stack across                 E, Esc / B        Close
  D-Pad / Left Stick        Choose a slot                       LB-RB             Change tab

The Game Menu pauses and saves the world. It switches Creative/Survival, keeps
it always day, turns rain and storms off, and sets the time of day and the
brightness. Open it, or Save and Quit, before switching the console off:
anything later may be lost.

worlds/ holds the worlds. Its file cinnabar-device.json tells them who you are:
when you copy worlds to another drive, take it along, or you start each of them
anew at the spawn point with an empty inventory.

This bundle ships no Mojang game assets. For the inventory and crafting screens
and full vanilla textures, sky, item icons, HUD sprites and audio, run
'make assets' on a desktop checkout and copy these files from
.local/assets/compiled/ into assets/ beside run.sh:
$(printf '  %s\n' "${CARRIERS[@]}")
EOF

mkdir -p -- "$DEST_DIR"
cp -a -- "$OUT_DIR"/* "$DEST_DIR/"
echo "Staged THEA1200 ARM32 bundle in $DEST_DIR"
ls -lh -- "$DEST_DIR"

if [[ -n "$ARCHIVE_DIR" ]]; then
    mkdir -p "$ARCHIVE_DIR"
    stem="cinnabar-thea1200-${VERSION}-${COMMIT_SHORT}-armhf"
    tar_path="$ARCHIVE_DIR/${stem}.tar.gz"
    zip_path="$ARCHIVE_DIR/${stem}.zip"
    tar -C "$stage_parent" -czf "$tar_path" cinnabar-thea1200
    python3 -c '
import os, sys, zipfile
root_parent, folder, out_zip = sys.argv[1], sys.argv[2], sys.argv[3]
src = os.path.join(root_parent, folder)
with zipfile.ZipFile(out_zip, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
    for dirpath, dirnames, filenames in os.walk(src):
        dirnames.sort()
        filenames.sort()
        for name in filenames:
            full = os.path.join(dirpath, name)
            rel = os.path.relpath(full, root_parent)
            zf.write(full, rel)
' "$stage_parent" cinnabar-thea1200 "$zip_path"

    (
        cd "$ARCHIVE_DIR"
        sha256sum "${stem}.zip" "${stem}.tar.gz" > SHA256SUMS.txt
    )
    echo "Packed archives in $ARCHIVE_DIR:"
    ls -lh "$ARCHIVE_DIR"
fi
