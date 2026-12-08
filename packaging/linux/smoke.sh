#!/bin/sh
set -eu

test -x /usr/bin/mytube
for tool in ffmpeg ffprobe curl xdg-open zenity pkexec; do
    command -v "$tool" >/dev/null
done
python3 -c 'import ctypes; ctypes.CDLL("libmpv.so.2")'
/usr/lib/mytube/yt-dlp --version
/usr/lib/mytube/qjs -e '1'

scratch="$(mktemp -d)"
trap 'rm -r "$scratch"' EXIT
export MYTUBE_DATA_DIR="$scratch/data"
export MYTUBE_SCAN_ROOTS="$scratch/empty"
export LIBGL_ALWAYS_SOFTWARE=1
mkdir "$MYTUBE_SCAN_ROOTS"
result=0
timeout 12 xvfb-run -a mytube || result=$?
test "$result" = 124
test -s "$MYTUBE_DATA_DIR/library.sqlite3"
