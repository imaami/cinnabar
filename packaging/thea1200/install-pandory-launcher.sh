#!/usr/bin/env bash
# Installs or removes a zero-terminal THEA1200 USB browser launcher for Cinnabar
# (e.g. Games/Minecraft (Cinnabar).hdf + .cfg) using an existing Pandory1200 app slot.
#
# No Pandory binary or runtime image (pandory.sqxz) is modified: this script builds a
# tiny SquashFS .app wrapper (AppRun -> /mnt/cinnabar-thea1200/run.sh), backs up the
# chosen slot's original .app so --uninstall restores it verbatim, and copies that
# slot's untouched .hdf/.cfg into the chosen USB folder (default: Games/).
set -euo pipefail

usage() {
    cat <<'EOF'
Usage:
  install-pandory-launcher.sh <USB_MOUNT> [OPTIONS]
  install-pandory-launcher.sh <USB_MOUNT> --uninstall [OPTIONS]

Options:
  --slot <NAME>     Pandory1200 app slot to bind (default: syncterm).
                    Supported: syncterm, openbor-legacy, opencubic,
                    milkytracker, atari800, hatari, zesarux
  --dest <SUBDIR>   USB folder for the launchable entry (default: Games).
                    Use "." to place it directly in the USB root.
  --name <TITLE>    Visible launcher name without extension
                    (default: "Minecraft (Cinnabar)")
  --uninstall       Remove the launcher entry and restore the original .app
  -h, --help        Show this help message
EOF
}

if [[ $# -lt 1 ]]; then
    usage >&2
    exit 2
fi

USB_ROOT=""
SLOT="syncterm"
DEST_SUBDIR="Games"
ENTRY_NAME="Minecraft (Cinnabar)"
UNINSTALL=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        --slot)
            SLOT="${2:?--slot requires a value}"
            shift 2
            ;;
        --dest)
            DEST_SUBDIR="${2:?--dest requires a value}"
            shift 2
            ;;
        --name)
            ENTRY_NAME="${2:?--name requires a value}"
            shift 2
            ;;
        --uninstall)
            UNINSTALL=1
            shift
            ;;
        -*)
            echo "error: unknown option: $1" >&2
            exit 2
            ;;
        *)
            if [[ -z "$USB_ROOT" ]]; then
                USB_ROOT="$1"
                shift
            else
                echo "error: unexpected positional argument: $1" >&2
                exit 2
            fi
            ;;
    esac
done

if [[ -z "$USB_ROOT" ]]; then
    echo "error: missing <USB_MOUNT> argument" >&2
    exit 2
fi
if [[ ! -d "$USB_ROOT" ]]; then
    echo "error: USB mount directory does not exist: $USB_ROOT" >&2
    exit 1
fi

case "$SLOT" in
    syncterm)
        HDF_STEM="Start SyncTERM (BBS Client)"
        APP_REL="Pandory/.Apps/SyncTERM/SyncTERM.app"
        ;;
    openbor-legacy)
        HDF_STEM="Start OpenBOR Legacy (Beat-em-ups)"
        APP_REL="Pandory/.Apps/OpenBOR Legacy/OpenBOR Legacy.app"
        ;;
    opencubic)
        HDF_STEM="Start OpenCubic (MOD-Player)"
        APP_REL="Pandory/.Apps/OpenCubic/OpenCubic.app"
        ;;
    milkytracker)
        HDF_STEM="Start MilkyTracker (MOD-Tracker)"
        APP_REL="Pandory/.Apps/MilkyTracker/MilkyTracker.app"
        ;;
    atari800)
        HDF_STEM="Start Atari800 (Atari 8-Bit)"
        APP_REL="Pandory/.Apps/Atari800/Atari800.app"
        ;;
    hatari)
        HDF_STEM="Start Hatari (Atari ST)"
        APP_REL="Pandory/.Apps/Hatari/Hatari.app"
        ;;
    zesarux)
        HDF_STEM="Start Zesarux (Spectrum)"
        APP_REL="Pandory/.Apps/ZEsarUX/ZEsarUX.app"
        ;;
    *)
        echo "error: unsupported --slot '$SLOT'" >&2
        usage >&2
        exit 2
        ;;
esac

if [[ "$DEST_SUBDIR" == "." ]]; then
    DEST_DIR="$USB_ROOT"
else
    DEST_DIR="$USB_ROOT/$DEST_SUBDIR"
fi

SRC_HDF="$USB_ROOT/Pandory/${HDF_STEM}.hdf"
SRC_CFG="$USB_ROOT/Pandory/${HDF_STEM}.cfg"
APP_PATH="$USB_ROOT/$APP_REL"
APP_BACKUP="${APP_PATH}.pandory-orig"
OUT_HDF="$DEST_DIR/${ENTRY_NAME}.hdf"
OUT_CFG="$DEST_DIR/${ENTRY_NAME}.cfg"

if [[ "$UNINSTALL" == "1" ]]; then
    rm -f -- "$OUT_HDF" "$OUT_CFG"
    if [[ -f "$APP_BACKUP" ]]; then
        mv -f -- "$APP_BACKUP" "$APP_PATH"
        echo "Restored original $APP_REL"
    fi
    echo "Removed launcher $OUT_HDF"
    exit 0
fi

if ! command -v mksquashfs >/dev/null 2>&1; then
    echo "error: mksquashfs is required (install squashfs-tools)" >&2
    exit 1
fi
if [[ ! -f "$SRC_HDF" || ! -f "$SRC_CFG" ]]; then
    echo "error: expected Pandory1200 slot files not found:" >&2
    echo "  $SRC_HDF" >&2
    echo "  $SRC_CFG" >&2
    exit 1
fi
if [[ ! -f "$APP_PATH" && ! -f "$APP_BACKUP" ]]; then
    echo "error: expected Pandory1200 app bundle not found: $APP_PATH" >&2
    exit 1
fi
if [[ ! -f "$USB_ROOT/cinnabar-thea1200/run.sh" ]]; then
    echo "warning: $USB_ROOT/cinnabar-thea1200/run.sh does not exist yet (copy cinnabar-thea1200/ to the USB root before launching)" >&2
fi

stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/app"

cat >"$stage/app/AppRun" <<'EOF'
#!/bin/sh
set -eu
export PATH=/bin:/usr/bin:/sbin:/usr/sbin
export SDL_AUDIODRIVER=alsa
export SDL_VIDEODRIVER=malifb
for root in /mnt /run/media/usb; do
    if [ -r "$root/gamecontrollerdb.txt" ]; then
        export SDL_GAMECONTROLLERCONFIG_FILE="$root/gamecontrollerdb.txt"
    fi
    if [ -f "$root/cinnabar-thea1200/run.sh" ]; then
        exec /bin/sh "$root/cinnabar-thea1200/run.sh" "$@" >"$root/cinnabar-thea1200/cinnabar.log" 2>&1
    fi
done
echo "Cinnabar THEA1200 not found at /mnt/cinnabar-thea1200/run.sh" >&2
exit 66
EOF
chmod 0755 "$stage/app/AppRun"

mksquashfs "$stage/app" "$stage/cinnabar.app" \
    -comp xz -b 131072 -noappend -all-root -no-progress >/dev/null

if [[ ! -f "$APP_BACKUP" ]]; then
    mv -- "$APP_PATH" "$APP_BACKUP"
    echo "Backed up original $APP_REL -> ${APP_REL}.pandory-orig"
fi
install -m 0755 "$stage/cinnabar.app" "$APP_PATH"

mkdir -p -- "$DEST_DIR"
cp -- "$SRC_HDF" "$OUT_HDF"
cp -- "$SRC_CFG" "$OUT_CFG"

echo "Installed THEA1200 launcher:"
echo "  Launcher : $OUT_HDF"
echo "  App hook : $APP_REL (slot=$SLOT)"
echo "On THEA1200, open the USB icon -> ${DEST_SUBDIR}/ -> ${ENTRY_NAME}."
echo "Keep Pandory/${HDF_STEM}.hdf in place; run with --uninstall to revert cleanly."
