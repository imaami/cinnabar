#!/bin/sh
CDPATH='' cd -P -- "$(dirname -- "$0")" || exit 1
umask 077
ulimit -c 0 2>/dev/null || :
case "$#:$1" in 0:|1:--smoke) ;; *) echo 'Usage: sh check.sh [--smoke]' >&2; exit 64 ;; esac
i=0
while [ -e "RELIEF2-$i.txt" ] || [ -L "RELIEF2-$i.txt" ]; do
    i=$((i + 1))
    [ "$i" -lt 1000 ] || exit 1
done
file="RELIEF2-$i.txt"
set -C
exec 3>"$file" || exit 1
echo "Testing graphics. The offscreen pass has no window. Log: $file"

# Keep a failing display driver isolated from the next attempt.
try_mode() {
    label=$1
    shift
    echo "=== $abi $label ==="
    if command -v timeout >/dev/null 2>&1; then
        timeout 45 "$binary" "$@"
    else
        "$binary" "$@"
    fi
    rc=$?
    echo "$abi $label status=$rc"
    case $rc in
        0|2)
            if [ "$label" = pbuffer ]; then
                if [ "$best" = 1 ]; then best=3; fi
            elif [ "$best" != 0 ]; then
                best=$rc
            fi ;;
        130) stop=yes ;;
    esac
}

best=1
stop=no
{
    uname -srm
    if [ -n "$DISPLAY" ]; then echo "DISPLAY=yes"; else echo "DISPLAY=no"; fi
    for path in /dev/mali* /dev/dri/card* /dev/dri/render* /dev/fb*; do
        [ -e "$path" ] || continue
        r=no w=no
        if [ -r "$path" ]; then r=yes; fi
        if [ -w "$path" ]; then w=yes; fi
        echo "device=$path readable=$r writable=$w"
    done
    for abi in armhf arm64; do
        binary="./$abi/thea1200"
        case $abi in
            armhf) loader=/lib/ld-linux-armhf.so.3 ;;
            arm64) loader=/lib/ld-linux-aarch64.so.1 ;;
        esac
        if [ ! -f "$binary" ]; then echo "$abi missing file $binary"; continue; fi
        if [ ! -x "$binary" ]; then echo "$abi cannot execute $binary (mode or mount)"; continue; fi
        if [ ! -e "$loader" ]; then echo "$abi missing ELF interpreter $loader"; continue; fi
        echo "$abi binary and interpreter present"
        if [ -z "$DISPLAY" ] && [ -z "$SDL_VIDEODRIVER" ]; then
            SDL_VIDEODRIVER=malifb try_mode malifb "$@"
            [ "$stop" = no ] || break
            case $rc in 0|2|126|127) continue ;; esac
        fi
        try_mode window "$@"
        [ "$stop" = no ] || break
        case $rc in 0|2|126|127) continue ;; esac
        if [ -n "$DISPLAY" ] && [ -z "$SDL_VIDEODRIVER" ]; then
            SDL_VIDEODRIVER=malifb try_mode malifb "$@"
            [ "$stop" = no ] || break
            case $rc in 0|2|126|127) continue ;; esac
        fi
        try_mode pbuffer --pbuffer "$@"
        [ "$stop" = no ] || break
        case $rc in 0|2) try_mode copy --copy "$@" ;; esac
        [ "$stop" = no ] || break
    done
    if [ "$stop" = yes ]; then best=130; fi
    echo "Result=$best (0 window, 1 failed, 2 software window, 3 offscreen only, 130 stopped)"
} >&3 2>&1
exec 3>&-
cat "$file" || exit 1
exit "$best"
