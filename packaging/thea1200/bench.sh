#!/bin/sh
# Measure the real offline client at the same radii as the relief probe.
CDPATH='' cd -P -- "$(dirname -- "$0")" || exit 1
umask 077
ulimit -c 0 2>/dev/null || :
i=0
while [ -e "CINNABAR-$i.txt" ] || [ -L "CINNABAR-$i.txt" ]; do
    i=$((i + 1))
done
log="CINNABAR-$i.txt"
set -C
exec 3>"$log" || exit 1
echo "Saving offline results to $log"
head -n 2 README.txt >&3
status=0
for radius in 2 3 5; do
    echo "Testing radius $radius"
    sh run.sh --offline --benchmark --render-distance "$radius" >&3 2>&1 || {
        status=$?
        echo "radius=$radius exit=$status" >&3
        break
    }
done
exec 3>&-
cat "$log" || exit 1
exit "$status"
