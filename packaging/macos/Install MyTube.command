#!/bin/sh
set -eu
cd "$(dirname "$0")"
MYTUBE_INSTALL_APP="$PWD/MyTube.app" exec /bin/sh ./.install.sh
