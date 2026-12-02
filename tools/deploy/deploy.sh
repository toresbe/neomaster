#!/bin/sh
# Build neomaster for the BeoMaster 5 and put it there: one command from a checkout.
#
#   tools/deploy/deploy.sh [--host HOST] [--build docker|native|skip] [--no-setup] [--no-restart]
#
# Builds the i686 binary (in a linux/386 rust:1-bookworm container, as tools/bringup does, or
# with the cross toolchain of doc/rust-workspace.md), copies it to ~/neomaster/bin/neomaster on
# the box (the old one kept as neomaster.<git hash of the old deploy>, or neomaster.prev),
# installs the launch scripts (run.sh, start-x.sh, stop.sh), runs box/setup.sh as root
# (packages, AirPlay, sound card fix, udev, groups), and restarts neomaster.
#
# Needs: ssh to the box with passwordless sudo. ~/neomaster/ma.env on the box (MA_URL and
# MA_TOKEN for Music Assistant) is left alone; create it by hand.
set -e
HOST=toresbe@192.168.2.75
BUILD=$(command -v docker >/dev/null && echo docker || echo native)
SETUP=1
RESTART=1
while [ $# -gt 0 ]; do
  case $1 in
    --host) HOST=$2; shift ;;
    --build) BUILD=$2; shift ;;
    --no-setup) SETUP= ;;
    --no-restart) RESTART= ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
    *) echo "unknown option $1 (--help)"; exit 2 ;;
  esac
  shift
done
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
log() { printf '\033[1m== %s\033[0m\n' "$*"; }
REV=$(git -C "$REPO" rev-parse --short HEAD)$(git -C "$REPO" diff --quiet HEAD || echo -dirty)

case $BUILD in
  docker)
    log "building $REV for i686 in docker"
    image=neomaster-i686-build-2  # bump when the packages below change
    if ! docker image inspect $image >/dev/null 2>&1; then
      printf 'FROM --platform=linux/386 rust:1-bookworm\nRUN apt-get update && apt-get install -y --no-install-recommends libasound2-dev libturbojpeg0-dev pkg-config && rm -rf /var/lib/apt/lists/*\n' \
        | docker build --platform linux/386 -t $image -
    fi
    mkdir -p "$REPO/target/i686-docker"
    docker run --rm --platform linux/386 --user "$(id -u):$(id -g)" -v "$REPO:/src" -w /src \
      -e CARGO_HOME=/src/target/i686-docker/cargo-home -e CARGO_TARGET_DIR=/src/target/i686-docker \
      $image cargo build --release -p neomaster
    BIN=$REPO/target/i686-docker/release/neomaster
    ;;
  native)
    log "cross-building $REV for i686-unknown-linux-gnu"
    (cd "$REPO" && PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_PATH_i686_unknown_linux_gnu=${PKG_CONFIG_PATH_i686_unknown_linux_gnu:-/usr/lib/i386-linux-gnu/pkgconfig} \
      CARGO_TARGET_I686_UNKNOWN_LINUX_GNU_RUSTFLAGS=${CARGO_TARGET_I686_UNKNOWN_LINUX_GNU_RUSTFLAGS:--L /usr/lib/i386-linux-gnu} \
      cargo build --release --target i686-unknown-linux-gnu -p neomaster)
    BIN=$REPO/target/i686-unknown-linux-gnu/release/neomaster
    ;;
  skip) BIN=${NM_BIN:-$REPO/target/i686-docker/release/neomaster} ;;
  *) echo "--build docker|native|skip"; exit 2 ;;
esac
[ -x "$BIN" ] || { echo "no binary at $BIN"; exit 1; }

log "copying to $HOST:~/neomaster"
ssh "$HOST" 'mkdir -p ~/neomaster/bin ~/neomaster/setup'
scp -q "$BIN" "$HOST:neomaster/bin/neomaster.$REV.new"
scp -q "$HERE/box/run.sh" "$HERE/box/start-x.sh" "$HERE/box/stop.sh" "$HOST:neomaster/"
scp -q "$HERE/box/setup.sh" "$REPO/tools/udev/60-neomaster-panel.rules" "$HOST:neomaster/setup/"
ssh "$HOST" "cd ~/neomaster && chmod +x run.sh start-x.sh stop.sh setup/setup.sh bin/neomaster.$REV.new \
  && old=\$(cat bin/REVISION 2>/dev/null || echo prev) \
  && { [ ! -e bin/neomaster ] || cp -p bin/neomaster bin/neomaster.\$old; } \
  && mv bin/neomaster.$REV.new bin/neomaster && echo $REV > bin/REVISION"

if [ -n "$SETUP" ]; then
  log "setting up the box"
  ssh "$HOST" 'sudo sh ~/neomaster/setup/setup.sh "$(id -un)"'
fi
if [ -n "$RESTART" ]; then
  log "restarting neomaster"
  ssh "$HOST" '~/neomaster/stop.sh; ~/neomaster/run.sh'
fi
log "deployed $REV"
