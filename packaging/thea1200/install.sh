#!/bin/sh
# Puts the game on a USB stick with Pandory1200 and into the stick's menu on the THEA1200, and updates it.
#
# The console's menu starts only Amiga software, and Pandory only the programs it knows. So the game takes
# the place of one of these, its slot: launcher.app stands in for the program, and a copy of the program's
# start file is the menu entry. Pandory's files are moved and copied, never opened or changed.
set -eu

usage() {
    cat <<'END'
Usage: install.sh -s SLOT USB_STICK
       install.sh -s SLOT --uninstall USB_STICK
       install.sh -l

Puts the game on a USB stick that holds Pandory1200, and into the stick's menu
on the THEA1200. Run it again to update the game: worlds and settings stay.

  -s, --slot SLOT    The Pandory program whose place the game takes
  -l, --list-slots   List the slots
      --uninstall    Take the game out of the menu and put Pandory's program
                     back; the game's folder with the worlds stays
      --dest FOLDER  Folder of the menu entry, "." for the top of the stick
                     (default: Games)
      --name NAME    Name of the menu entry (default: Minecraft (Cinnabar))
  -h, --help         Show this help
END
}

# A slot's name, its program, and the program's start file in Pandory/ and package in Pandory/.Apps/.
slots() {
    cat <<'END'
syncterm|SyncTERM (BBS client)|Start SyncTERM (BBS Client)|SyncTERM/SyncTERM.app
openbor-legacy|OpenBOR Legacy (beat 'em ups)|Start OpenBOR Legacy (Beat-em-ups)|OpenBOR Legacy/OpenBOR Legacy.app
opencubic|OpenCubic (MOD player)|Start OpenCubic (MOD-Player)|OpenCubic/OpenCubic.app
milkytracker|MilkyTracker (MOD tracker)|Start MilkyTracker (MOD-Tracker)|MilkyTracker/MilkyTracker.app
atari800|Atari800 (Atari 8-bit)|Start Atari800 (Atari 8-Bit)|Atari800/Atari800.app
hatari|Hatari (Atari ST)|Start Hatari (Atari ST)|Hatari/Hatari.app
zesarux|ZEsarUX (Spectrum)|Start Zesarux (Spectrum)|ZEsarUX/ZEsarUX.app
END
}

list_slots() {
    slots | while IFS='|' read -r name program _; do
        printf '  %-16s%s\n' "$name" "$program"
    done
}

fail() {
    echo "error: $1" >&2
    exit "${2:-1}"
}

slot='' stick='' uninstall=0 dest=Games title='Minecraft (Cinnabar)'
while [ $# -gt 0 ]; do
    case $1 in
        -h | --help)
            usage
            exit 0
            ;;
        -l | --list-slots)
            list_slots
            exit 0
            ;;
        -s | --slot)
            slot=${2:-}
            [ $# -lt 2 ] || shift
            ;;
        --slot=*) slot=${1#*=} ;;
        --dest | --name)
            [ $# -ge 2 ] || fail "$1 needs a value" 2
            if [ "$1" = --dest ]; then dest=$2; else title=$2; fi
            shift
            ;;
        --uninstall) uninstall=1 ;;
        -*) fail "unknown option $1 (--help lists them)" 2 ;;
        *)
            [ -z "$stick" ] || fail "more than one USB stick: $stick and $1" 2
            stick=$1
            ;;
    esac
    shift
done

if [ -z "$slot" ]; then
    echo "Nothing done: choose the Pandory program whose place the game takes with -s (--slot)." >&2
    list_slots >&2
    exit 2
fi
found=$(slots | while IFS= read -r line; do
    case $line in "$slot|"*) printf '%s\n' "$line" ;; esac
done)
if [ -z "$found" ]; then
    echo "error: there is no slot $slot. Choose one of these with -s (--slot):" >&2
    list_slots >&2
    exit 2
fi
IFS='|' read -r _ program start package <<END
$found
END
[ -n "$stick" ] || fail "name the folder where the USB stick is mounted, as in: install.sh -s $slot /media/usb" 2

here=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd)
apps=$stick/Pandory/.Apps
app=$apps/$package
menu=$stick
[ "$dest" = . ] || menu=$stick/$dest
entry=$menu/$title
# Where Pandory's own program waits while the game has its slot.
kept=.pandory-orig

# Whether a package is the game's launcher, of whatever version. Pandory's programs take megabytes.
is_launcher() {
    [ -f "$1" ] && [ "$(wc -c <"$1")" -lt 65536 ]
}

# Gives a slot back to Pandory's own program. A newer Pandory copied over the stick has already done so.
give_back() {
    if [ ! -f "$1$kept" ]; then
        return
    elif [ -f "$1" ] && ! is_launcher "$1"; then
        rm -f -- "$1$kept"
    else
        mv -f -- "$1$kept" "$1"
    fi
}

for file in "$stick/Pandory/$start.hdf" "$stick/Pandory/$start.cfg"; do
    [ -f "$file" ] || fail "there is no Pandory1200 with $program on $stick: $file is missing"
done
[ -f "$app" ] || [ -f "$app$kept" ] || fail "there is no Pandory1200 with $program on $stick: $app is missing"
[ -w "$stick" ] || fail "cannot write to $stick. Is it mounted read-only?"

if [ "$uninstall" = 1 ]; then
    [ -f "$app$kept" ] || is_launcher "$app" || fail "the game is not in the slot $slot"
    give_back "$app"
    rm -f -- "$entry.hdf" "$entry.cfg"
    sync
    echo "$title is out of the menu, and $program is back. The worlds stay in $stick/cinnabar-thea1200/worlds."
    exit 0
fi

for file in cinnabar-thea1200 launcher.app; do
    [ -f "$here/$file" ] || fail "$file is missing beside install.sh. Run the install.sh of a finished build."
done
game=$stick/cinnabar-thea1200
mkdir -p -- "$game"
if [ "$here" != "$(CDPATH='' cd -P -- "$game" && pwd)" ]; then
    echo "Copying the game to $game. This takes a while."
    for item in "$here"/*; do
        case ${item##*/} in
            # The game and bench.sh write these. The stick keeps its own.
            worlds | cinnabar-options.* | cinnabar*.log | CINNABAR-*.txt) ;;
            *) cp -R -- "$item" "$game/" ;;
        esac
    done
    # What this script was called while it only filled the slot.
    rm -f -- "$game/install-pandory-launcher.sh"
fi

# Only one slot is ever taken.
slots | while IFS='|' read -r name _ _ other; do
    [ "$name" = "$slot" ] || give_back "$apps/$other"
done
if [ -f "$app" ] && ! is_launcher "$app"; then
    mv -f -- "$app" "$app$kept"
fi
cp -- "$here/launcher.app" "$app"
mkdir -p -- "$menu"
cp -- "$stick/Pandory/$start.hdf" "$entry.hdf"
# The console keeps the player's settings for the entry in its .cfg.
[ -f "$entry.cfg" ] || cp -- "$stick/Pandory/$start.cfg" "$entry.cfg"
echo "Writing everything to the stick."
sync

echo "Done. On the THEA1200, open the USB stick and start ${entry#"$stick/"}. It takes the place of $program."
set -- "$game"/assets/*.mcbea
[ -f "$1" ] || echo "Minecraft's own pictures and sounds are still missing: $game/README.txt tells how to add them."
echo "Unmount the stick before pulling it out."
