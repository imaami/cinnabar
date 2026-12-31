#!/bin/sh
# Exercise the real decision tree without relying on the host's Linux loader paths.
CDPATH='' cd -P -- "$(dirname -- "$0")/.." || exit 1
scratch=$(mktemp -d) || exit 1
trap 'rm -rf -- "$scratch"' EXIT
sed 's|loader=/lib/|loader=./lib/|' check.sh >"$scratch/check.sh" || exit 1
cd "$scratch" || exit 1
mkdir lib armhf arm64 || exit 1
touch lib/ld-linux-armhf.so.3 || exit 1
cat >armhf/thea1200 <<'END'
#!/bin/sh
case "$1" in
    --pbuffer) exit "$OFFSCREEN" ;;
    --copy) exit "$COPY" ;;
    *) exit "$WINDOW" ;;
esac
END
chmod +x armhf/thea1200 && cp -p armhf/thea1200 arm64/ || exit 1
expect_status() {
    expected=$1
    shift
    sh check.sh "$@" >output 2>&1
    actual=$?
    if [ "$expected" != "$actual" ]; then
        cat output >&2
        echo "Expected $expected, got $actual" >&2
        exit 1
    fi
}
echo previous >RELIEF2-0.txt
unset SDL_VIDEODRIVER DISPLAY WAYLAND_DISPLAY
export WINDOW=1 OFFSCREEN=0 COPY=0
expect_status 0 --smoke
grep -q 'armhf malifb status=1' output || exit 1
grep -qx previous RELIEF2-0.txt || exit 1
grep -q 'arm64 missing ELF interpreter' RELIEF2-1.txt || exit 1
grep -q 'armhf copy status=0' RELIEF2-1.txt || exit 1
for env_var in DISPLAY WAYLAND_DISPLAY SDL_VIDEODRIVER; do
    export "$env_var=test"
    expect_status 0 --smoke
    if grep -q 'malifb status' output; then exit 1; fi
    unset "$env_var"
done
COPY=1
expect_status 3
OFFSCREEN=1
expect_status 1
if grep -q 'copy status' output; then exit 1; fi
WINDOW=2
expect_status 2
if grep -q 'pbuffer status' output; then exit 1; fi
WINDOW=130
expect_status 130
if grep -q 'pbuffer status' output; then exit 1; fi
expect_status 64 --typo
rm arm64/thea1200
WINDOW=0
expect_status 0
grep -q 'arm64 missing file' output || exit 1
echo 'Runner tests passed'
