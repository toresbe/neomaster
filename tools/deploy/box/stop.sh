#!/bin/sh
# Stop neomaster; with "all", the bare X server too.
NM=$HOME/neomaster
[ -f $NM/neomaster.pid ] && kill "$(cat $NM/neomaster.pid)" 2>/dev/null && echo "neomaster stopped"
rm -f $NM/neomaster.pid
if [ "$1" = all ] && [ -f $NM/xorg.pid ]; then sudo kill "$(cat $NM/xorg.pid)" && echo "Xorg stopped"; rm -f $NM/xorg.pid; fi
