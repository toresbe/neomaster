#!/bin/sh
# Start neomaster on the BM5: the panel UI on its X display, the real panel and PC2 over USB,
# link source role. Installed to ~/neomaster by tools/deploy/deploy.sh. Stop: ~/neomaster/stop.sh
set -e
NM=$HOME/neomaster
if [ -f $NM/neomaster.pid ] && kill -0 "$(cat $NM/neomaster.pid)" 2>/dev/null; then
  echo "already running (pid $(cat $NM/neomaster.pid))"; exit 0
fi
# Bare X server (VESA, no window manager) if none is running.
pgrep -x Xorg >/dev/null || $NM/start-x.sh
if [ -z "$DISPLAY" ] && pgrep -a Xorg | grep -q "$NM/xauth"; then DISPLAY=:0; XAUTHORITY=$NM/xauth; fi
# Display: $DISPLAY if given, else the first running Xorg's display; copy its auth file if it has one.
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
# Stock look from the box's own Windows disk, mounted read-only.
if ! mountpoint -q /mnt/bm5-win; then
  sudo mkdir -p /mnt/bm5-win && sudo mount -t ntfs-3g -o ro /dev/sda2 /mnt/bm5-win || true
fi
[ -f /mnt/bm5-win/WINDOWS/Fonts/BeoFont.ttf ] && export NEOMASTER_STOCK_ASSETS=/mnt/bm5-win
# Music Assistant address and token (MA_URL, MA_TOKEN), kept out of the repository.
[ -f $NM/ma.env ] && { set -a; . $NM/ma.env; set +a; }
# Audible N.MUSIC: --sim defaults the built-in Sendspin player to ALSA "null". The BM5's line
# out to the PC2 is the VIA VT1708 analog output (card 1); card 0 / "default" is the USB A.AUX
# capture adapter, so name it explicitly.
export NEOMASTER_PLAYER_NAME="${NEOMASTER_PLAYER_NAME:-BeoMaster 5}"
export NEOMASTER_PLAYER_DEVICE=${NEOMASTER_PLAYER_DEVICE:-plughw:CARD=VT82xx,DEV=0}
export NEOMASTER_AUX_PLAYBACK=${NEOMASTER_AUX_PLAYBACK:-plughw:CARD=VT82xx,DEV=0}   # A.AUX loop and AirPlay
export RUST_LOG=${RUST_LOG:-info}
setsid nohup $NM/bin/neomaster --sim --panel --usb --role link-source --debug-tcp 7155 --debug-tcp-inject \
  --debug-record /var/tmp/nm-$(date +%s).jsonl >> $NM/neomaster.log 2>&1 < /dev/null &
echo $! > $NM/neomaster.pid
echo "started pid $! on DISPLAY=$DISPLAY"
