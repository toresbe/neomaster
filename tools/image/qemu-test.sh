#!/bin/bash
# Boot a neomaster image in QEMU (i386, as a USB stick) and check that it comes up: systemd
# reaches neomaster, the X server and neomaster stay up, and /data grows to fill the stick.
# Takes a screenshot of the panel UI.
#
#   tools/image/qemu-test.sh IMAGE.img [--out DIR] [--timeout SECONDS] [--interactive]
#
# Works on a copy, enlarged to 2 GiB; the image itself is left alone. Needs qemu-system-i386,
# mtools, python3. --interactive opens a QEMU window instead of checking (needs a display).
set -euo pipefail
IMG=${1:?usage: qemu-test.sh IMAGE.img [--out DIR] [--timeout SECONDS] [--interactive]}
shift
OUT=$(dirname "$IMG")/qemu-test
TIMEOUT=900
INTERACTIVE=
while [ $# -gt 0 ]; do
  case $1 in
    --out) OUT=$2; shift ;;
    --timeout) TIMEOUT=$2; shift ;;
    --interactive) INTERACTIVE=1 ;;
    *) echo "unknown option $1"; exit 2 ;;
  esac
  shift
done
mkdir -p "$OUT"
DISK=$OUT/stick.img
SERIAL=$OUT/serial.log
MON=$OUT/monitor.sock
cp --sparse=always "$IMG" "$DISK"
truncate -s 2G "$DISK"

# A boot entry that logs everything to the serial port, in place of the quiet default.
export MTOOLS_SKIP_CHECK=1
mcopy -n -i "$DISK@@1M" ::/boot/grub/grub.cfg "$OUT/grub.cfg.orig"
cmd=$(grep -m1 '^ *linux ' "$OUT/grub.cfg.orig" | sed -e 's/^ *linux //' -e 's/ quiet//; s/ loglevel=[0-9]//; s/ console=[^ ]*//g')
cat > "$OUT/grub.cfg" <<EOF
set timeout=0
serial --unit=0 --speed=115200
terminal_output serial
menuentry "neomaster (QEMU test)" {
  linux $cmd console=tty1 console=ttyS0,115200 systemd.show_status=1 systemd.journald.forward_to_console=1
  initrd /initrd.img
}
EOF
mcopy -o -i "$DISK@@1M" "$OUT/grub.cfg" ::/boot/grub/grub.cfg
echo "kernel command line: $cmd"

QEMU=(qemu-system-i386 -m 1024 -smp 1 -vga std
  -usb -device usb-ehci,id=ehci
  -drive if=none,id=stick,format=raw,file="$DISK"
  -device usb-storage,bus=ehci.0,drive=stick,bootindex=0
  -nic user,model=e1000)
ACCEL=tcg
[ -e /dev/kvm ] && [ -w /dev/kvm ] && ACCEL=kvm
if [ -n "$INTERACTIVE" ]; then
  exec "${QEMU[@]}" -accel $ACCEL -serial stdio
fi
monitor() {
  python3 - "$MON" "$1" <<'PY'
import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.settimeout(5)
time.sleep(0.3); s.recv(65536)
s.sendall((sys.argv[2] + "\n").encode()); time.sleep(1.5)
try: s.recv(65536)
except Exception: pass
PY
}
stop_qemu() { monitor quit 2>/dev/null || kill $QPID 2>/dev/null; wait $QPID 2>/dev/null || true; }
fail() {
  echo "FAIL: $*"
  echo "---- serial log of the first boot, from the initramfs on"
  tr -d '\r' < "$SERIAL" | awk '/Run \/init as init process/ {on=1} on && /Linux version/ {exit} on' | head -400
  echo "---- serial log (last 60 lines)"; tail -60 "$SERIAL" | tr -d '\r'
  stop_qemu; exit 1
}

# One boot. -no-reboot makes a reset (a triple fault, or the kernel rebooting) end QEMU, and
# -d cpu_reset logs the CPU state at that moment. Returns 3 when the machine reset before
# neomaster started.
boot() {
  rm -f "$SERIAL" "$MON" "$OUT/qemu-$1.log"
  "${QEMU[@]}" -accel "$1" -no-reboot -d guest_errors,cpu_reset -D "$OUT/qemu-$1.log" \
    -display none -serial file:"$SERIAL" -monitor unix:"$MON",server,nowait &
  QPID=$!
  trap 'kill $QPID 2>/dev/null || true' EXIT
  started=
  t0=$(date +%s)
  while :; do
    sleep 5
    now=$(( $(date +%s) - t0 ))
    grep -qa 'Kernel panic' "$SERIAL" && fail "kernel panic"
    if ! kill -0 $QPID 2>/dev/null; then
      [ -z "$started" ] && return 3
      fail "QEMU exited (the machine reset) while neomaster ran"
    fi
    if [ -z "$started" ] && grep -qa 'Started.*neomaster.service\|Started neomaster' "$SERIAL"; then
      started=$now
      echo "neomaster started after ${now}s ($1); watching it for 30 s"
    fi
    if [ -n "$started" ] && [ $((now - started)) -ge 30 ]; then return 0; fi
    [ "$now" -lt "$TIMEOUT" ] || fail "neomaster did not start within ${TIMEOUT}s"
  done
}

rc=0; boot $ACCEL || rc=$?
if [ $rc = 3 ]; then
  echo "the machine reset during boot under $ACCEL; serial log up to there:"
  tr -d '\r' < "$SERIAL" | tail -15
  echo "---- QEMU's CPU state at the reset (last 40 lines of qemu-$ACCEL.log)"
  tail -40 "$OUT/qemu-$ACCEL.log" 2>/dev/null
  if [ $ACCEL = kvm ]; then
    # Seen on GitHub's runners now and then, always under KVM (nested virtualization) and right
    # after the initramfs starts udev. Boot again without KVM to tell the image from the host.
    echo "::warning::the image reset under KVM during boot; booting it again under TCG"
    rc=0; boot tcg || rc=$?
  fi
  [ $rc = 0 ] || fail "the machine reset during boot"
fi
monitor "screendump $OUT/screen.png -f png" || true
monitor "screendump $OUT/screen.ppm" || true
stop_qemu
trap - EXIT
tr -d '\r' < "$SERIAL" > "$OUT/serial.txt"

status=0
check() { if grep -qaE "$2" "$OUT/serial.txt"; then echo "ok:   $1"; else echo "FAIL: $1"; status=1; fi; }
check_not() { if grep -qaE "$2" "$OUT/serial.txt"; then echo "FAIL: $1"; grep -aE "$2" "$OUT/serial.txt" | head -5; status=1; else echo "ok:   $1"; fi; }
check "overlay root and /data mounted" 'growing /data|EXT4-fs \(sd[a-z]3\): mounted'
check "X server started" 'Started.*nm-xorg|Started X server for neomaster'
check "neomaster started" 'Started.*neomaster'
check_not "neomaster kept running" 'neomaster.service: (Main process exited|Failed with result)'
check_not "X server kept running" 'nm-xorg.service: (Main process exited|Failed with result)'
check_not "no failed units" '\[FAILED\]'
echo "---- neomaster's log"
grep -a 'neomaster\[' "$OUT/serial.txt" | head -40 || true
# The data partition should now end at the end of the 2 GiB disk.
end=$(sfdisk -d "$DISK" | awk -F'[=,]' '/stick.img3/ {print $2 + $4}')
if [ "${end:-0}" -ge $((2 * 1024 * 1024 * 2 - 2048)) ]; then echo "ok:   /data grew to the end of the stick"; else echo "FAIL: /data did not grow (ends at sector ${end:-?})"; status=1; fi
[ -s "$OUT/screen.png" ] && echo "screenshot: $OUT/screen.png"
exit $status
