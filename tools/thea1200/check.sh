#!/bin/sh
CDPATH='' cd -P -- "$(dirname -- "$0")" || exit 1
umask 077
ulimit -c 0 2>/dev/null || :
case "$#:$1" in 0:|1:--smoke) ;; *) echo 'Usage: sh check.sh [--smoke]' >&2; exit 64 ;; esac
i=0
while [ -e "RELIEF-$i.txt" ] || [ -L "RELIEF-$i.txt" ]; do
    i=$((i + 1))
    [ "$i" -lt 1000 ] || exit 1
done
file="RELIEF-$i.txt"
set -C
exec 3>"$file" || exit 1
echo "Look for three views of a colored landscape. Log: $file"
best=1
{
    uname -srm
    for abi in armhf arm64; do
        echo "=== $abi ==="
        if command -v timeout >/dev/null 2>&1; then
            timeout 45 "./$abi/thea1200" "$@"
        else
            "./$abi/thea1200" "$@"
        fi
        rc=$?
        echo "$abi status=$rc"
        case $rc in 0) best=0 ;; 2) if [ "$best" = 1 ]; then best=2; fi ;; esac
    done
} >&3 2>&1
exec 3>&-
cat "$file" || exit 1
exit "$best"
