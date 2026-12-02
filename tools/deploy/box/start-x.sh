#!/bin/sh
# Bare X server for neomaster: Xorg :0 on vt7 with the default (VESA) /etc/X11/xorg.conf, no WM.
# -noreset: openchrome only page-flips in the first server generation (drivers/openchrome, 0018).
NM=$HOME/neomaster
if pgrep -x Xorg >/dev/null; then echo "Xorg already running"; exit 0; fi
umask 077
rm -f $NM/xauth; touch $NM/xauth
xauth -f $NM/xauth add :0 . $(mcookie)
sudo setsid nohup /usr/lib/xorg/Xorg :0 -auth $NM/xauth -nolisten tcp -nocursor -s 0 -dpms vt7 -noreset \
  > $NM/xorg.out 2>&1 < /dev/null &
for i in $(seq 1 30); do
  DISPLAY=:0 XAUTHORITY=$NM/xauth xwininfo -root >/dev/null 2>&1 && break
  sleep 1
done
pgrep -x Xorg > $NM/xorg.pid
echo "Xorg pid $(cat $NM/xorg.pid)"
