#!/bin/sh
# The wheel lab on the BM5: stops the normal neomaster, runs ~/neomaster/bin/neomaster-wheel-lab
# with --wheel-lab on the real panel (LEFT / RIGHT cycle the menu wheel's motion models, made-up
# library, simulated PC2 so Masterlink is left alone), and starts the normal neomaster again
# when the lab ends: after $LAB_MINUTES (default 45) minutes, or at once with
#   ~/neomaster/wheel-lab.sh stop
set -e
NM=$HOME/neomaster
if [ "$1" = stop ]; then
  [ -f $NM/wheel-lab.pid ] && kill "$(cat $NM/wheel-lab.pid)" 2>/dev/null && echo "wheel lab stopping; normal neomaster restarts"
  exit 0
fi
[ -x $NM/bin/neomaster-wheel-lab ] || { echo "no $NM/bin/neomaster-wheel-lab"; exit 1; }
$NM/stop.sh || true
# The display and stock look as run.sh finds them.
pgrep -x Xorg >/dev/null || $NM/start-x.sh
if [ -z "$DISPLAY" ]; then
  line=$(pgrep -a Xorg | head -1)
  DISPLAY=$(echo "$line" | grep -o ' :[0-9]*' | head -1 | tr -d ' ')
  [ -n "$DISPLAY" ] || DISPLAY=:0
  auth=$(echo "$line" | sed -n 's/.* -auth \([^ ]*\).*/\1/p')
  if [ -n "$auth" ]; then
    sudo cat "$auth" > $NM/xauth; chmod 600 $NM/xauth; XAUTHORITY=$NM/xauth
  fi
fi
export DISPLAY XAUTHORITY
if ! mountpoint -q /mnt/bm5-win; then
  sudo mkdir -p /mnt/bm5-win && sudo mount -t ntfs-3g -o ro /dev/sda2 /mnt/bm5-win || true
fi
[ -f /mnt/bm5-win/WINDOWS/Fonts/BeoFont.ttf ] && export NEOMASTER_STOCK_ASSETS=/mnt/bm5-win
export RUST_LOG=${RUST_LOG:-info} NEOMASTER_AIRPLAY=0
minutes=${LAB_MINUTES:-45}
setsid nohup sh -c "
  timeout ${minutes}m $NM/bin/neomaster-wheel-lab --sim --panel --wheel-lab >> $NM/wheel-lab.log 2>&1 < /dev/null &
  echo \$! > $NM/wheel-lab.pid
  wait
  rm -f $NM/wheel-lab.pid
  sleep 1
  $NM/run.sh >> $NM/wheel-lab.log 2>&1
" > /dev/null 2>&1 < /dev/null &
sleep 1
echo "wheel lab running for up to $minutes minutes on DISPLAY=$DISPLAY; '$0 stop' ends it early"
