#!/bin/sh
# Runs install.sh against a made-up USB stick and a made-up build.
set -eu
CDPATH='' cd -P -- "$(dirname -- "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
stick=$scratch/stick
build=$scratch/build
menu="$stick/Games/Minecraft (Cinnabar)"
apps=$stick/Pandory/.Apps

# check WHAT COMMAND...: the command has to succeed.
check() {
    what=$1
    shift
    "$@" || {
        echo "FAILED: $what" >&2
        cat "$scratch/out" "$scratch/err" >&2
        exit 1
    }
}
# Runs install.sh and keeps what it printed. The first argument is the expected exit status.
run() {
    expected=$1
    shift
    status=0
    sh "$build/install.sh" "$@" >"$scratch/out" 2>"$scratch/err" || status=$?
    check "install.sh $* exits with $expected, not $status" [ "$status" = "$expected" ]
}
holds() { [ "$(cat "$1")" = "$2" ]; }
starts_with() { [ "$(head -n 1 "$1")" = "$2" ]; }
# The slots are listed below the first line of the messages.
slots_follow() { sed 1d "$scratch/err" | cmp -s - "$scratch/slots"; }
tells_about_the_option() { head -n 1 "$scratch/err" | grep -q -- '-s (--slot)'; }
# Everything on the stick with its contents.
listing() { find "$stick" -type f -exec cksum {} + | sort; }

# Pandory's programs take megabytes, and each has its own start file.
program() {
    mkdir -p "$apps/${2%/*}"
    { echo "$3"; dd if=/dev/zero bs=70000 count=1 2>/dev/null; } >"$apps/$2"
    echo "start $1" >"$stick/Pandory/$1.hdf"
    echo 'settings' >"$stick/Pandory/$1.cfg"
}
new_stick() {
    rm -rf "$stick"
    mkdir -p "$stick/Pandory/.fs"
    program 'Start SyncTERM (BBS Client)' SyncTERM/SyncTERM.app syncterm
    program 'Start OpenBOR Legacy (Beat-em-ups)' 'OpenBOR Legacy/OpenBOR Legacy.app' openbor-legacy
    program 'Start OpenCubic (MOD-Player)' OpenCubic/OpenCubic.app opencubic
    program 'Start MilkyTracker (MOD-Tracker)' MilkyTracker/MilkyTracker.app milkytracker
    program 'Start Atari800 (Atari 8-Bit)' Atari800/Atari800.app atari800
    program 'Start Hatari (Atari ST)' Hatari/Hatari.app hatari
    program 'Start Zesarux (Spectrum)' ZEsarUX/ZEsarUX.app zesarux
    listing >"$scratch/untouched"
}
new_build() {
    rm -rf "$build"
    mkdir -p "$build/assets" "$build/worlds/mine"
    for file in cinnabar-thea1200 launcher.app run.sh assets/terrain.mcbea; do echo "$1" >"$build/$file"; done
    cp install.sh "$build/"
    # What a game played from the build's own folder leaves there.
    for file in worlds/cinnabar-device.json worlds/mine/level.dat cinnabar-options.txt cinnabar.log CINNABAR-0.txt; do
        echo 'from the PC' >"$build/$file"
    done
}
untouched() { [ "$(listing)" = "$(cat "$scratch/untouched")" ]; }

new_build one
new_stick

# Without a slot nothing happens, and the slots are listed below one line about the option.
run 0 --list-slots
cp "$scratch/out" "$scratch/slots"
check 'every slot is listed' [ "$(wc -l <"$scratch/slots")" = 7 ]
run 0 -l
check '-l lists the same slots' cmp -s "$scratch/out" "$scratch/slots"
for arguments in '' "$stick" -s "$stick --slot" '--slot=' "--uninstall $stick"; do
    # shellcheck disable=SC2086 # several arguments on purpose
    run 2 $arguments
    check 'the first line tells about the option' tells_about_the_option
    check 'the slots follow' slots_follow
done
run 2 -s nothing "$stick"
check 'an unknown slot lists the real ones' slots_follow
run 2 -s syncterm
run 2 --colour "$stick"
run 2 -s syncterm "$stick" "$stick"
check 'none of this changes the stick' untouched

# Every listed slot can be taken and given back.
while read -r slot _; do
    new_stick
    run 0 -s "$slot" "$stick"
    taken=$(find "$apps" -name '*.pandory-orig')
    check "$slot keeps one program for later" [ "$(printf '%s\n' "$taken" | wc -l)" = 1 ]
    check "$slot keeps the right program" starts_with "$taken" "$slot"
    check "$slot starts the game" cmp -s "$build/launcher.app" "${taken%.pandory-orig}"
    check "$slot has a menu entry" grep -q '^start Start ' "$menu.hdf"
    check "$slot has settings" holds "$menu.cfg" settings
    check "$slot has the game" holds "$stick/cinnabar-thea1200/assets/terrain.mcbea" one
    check 'worlds from the PC stay there' [ ! -e "$stick/cinnabar-thea1200/worlds" ]
    run 0 --slot="$slot" --uninstall "$stick"
    rm -r "$stick/cinnabar-thea1200"
    check "$slot is as it was" untouched
done <"$scratch/slots"

# Updating keeps what belongs to the player.
new_stick
run 0 -s syncterm "$stick"
game=$stick/cinnabar-thea1200
mkdir -p "$game/worlds/hers"
for file in worlds/cinnabar-device.json worlds/hers/level.dat cinnabar-options.txt cinnabar.log CINNABAR-0.txt; do
    echo hers >"$game/$file"
done
echo 'set on the console' >"$menu.cfg"
echo hers >"$game/assets/extra.mcbea"
new_build two
run 0 -s syncterm "$stick"
for file in worlds/cinnabar-device.json worlds/hers/level.dat cinnabar-options.txt cinnabar.log CINNABAR-0.txt \
    assets/extra.mcbea; do
    check "$file stays hers" holds "$game/$file" hers
done
check 'no worlds come from the PC' [ ! -e "$game/worlds/mine" ]
check 'the entry keeps its settings' holds "$menu.cfg" 'set on the console'
check 'the game is the new one' holds "$game/cinnabar-thea1200" two
check 'so is the launcher' holds "$apps/SyncTERM/SyncTERM.app" two
check 'the program of the slot still waits' starts_with "$apps/SyncTERM/SyncTERM.app.pandory-orig" syncterm

# The copy on the stick can update the slot by itself, and only one slot is ever taken.
cp "$build/install.sh" "$game/"
status=0
sh "$game/install.sh" -s hatari "$stick" >"$scratch/out" 2>"$scratch/err" || status=$?
check 'the copy on the stick works' [ "$status" = 0 ]
check 'the first slot is free again' starts_with "$apps/SyncTERM/SyncTERM.app" syncterm
check 'and no longer kept' [ ! -e "$apps/SyncTERM/SyncTERM.app.pandory-orig" ]
check 'the new slot starts the game' holds "$apps/Hatari/Hatari.app" two
check 'the entry starts the new slot' holds "$menu.hdf" 'start Start Hatari (Atari ST)'
run 1 -s syncterm --uninstall "$stick"
check 'the wrong slot does not uninstall' [ -e "$menu.hdf" ]

# A newer Pandory copied over the stick brings its own programs back, which are the ones to keep then.
program 'Start Hatari (Atari ST)' Hatari/Hatari.app newer-hatari
run 0 -s hatari "$stick"
check 'the slot starts the game again' holds "$apps/Hatari/Hatari.app" two
run 0 -s hatari --uninstall "$stick"
check 'the newer program is back' starts_with "$apps/Hatari/Hatari.app" newer-hatari
check 'the older one is gone' [ ! -e "$apps/Hatari/Hatari.app.pandory-orig" ]
check 'the entry is gone' [ ! -e "$menu.hdf" ]
check 'the worlds stay' holds "$game/worlds/hers/level.dat" hers

run 0 -s hatari "$stick"
program 'Start Hatari (Atari ST)' Hatari/Hatari.app newest-hatari
run 0 -s hatari --uninstall "$stick"
check 'a program that is back already stays' starts_with "$apps/Hatari/Hatari.app" newest-hatari
check 'without the older one beside it' [ ! -e "$apps/Hatari/Hatari.app.pandory-orig" ]

# Other places and names for the entry.
new_stick
run 0 -s zesarux --dest . --name Minecraft "$stick"
check 'an entry at the top of the stick' holds "$stick/Minecraft.hdf" 'start Start Zesarux (Spectrum)'
check 'it is named in the end' grep -q 'start Minecraft\.' "$scratch/out"

# Sticks and builds that cannot work are left alone.
new_stick
rm "$stick/Pandory/Start SyncTERM (BBS Client).hdf"
listing >"$scratch/untouched"
run 1 -s syncterm "$stick"
check 'a stick without the program stays as it is' untouched
run 1 -s syncterm "$scratch/nowhere"
rm "$build/launcher.app"
run 1 -s hatari "$stick"
check 'an unfinished build changes nothing' untouched
if [ "$(id -u)" != 0 ]; then
    new_build three
    chmod 555 "$stick"
    run 1 -s hatari "$stick"
    chmod 755 "$stick"
    check 'a read-only stick is named as such' grep -q 'read-only' "$scratch/err"
    check 'and stays as it is' untouched
fi
echo 'Installer tests passed'
