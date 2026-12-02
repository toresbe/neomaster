#!/bin/sh
# Set up a BeoMaster 5 (Debian bookworm, i386) for neomaster. Idempotent; run as root, normally
# through tools/deploy/deploy.sh. USER_NAME is the account neomaster runs as.
#
#   - packages: shairport-sync (AirPlay, run by neomaster itself), avahi-daemon, alsa-utils
#     (A.AUX's alsaloop), ntfs-3g (stock assets from the Windows disk), x11 bits for start-x.sh
#   - shairport-sync's own service off: neomaster starts and stops its own copy
#   - the onboard HDA sound card's position fix (bdl_pos_adj=64): without it the driver logs
#     "IRQ timing workaround is activated ... Suggest a bigger bdl_pos_adj" and playback crackles
#     as it starts (heard on N.MUSIC and AirPlay, 2026-11-30)
#   - no HDA codec power saving (power_save=0): the codec powered down 1 s after each stream and
#     its DAC popped on every start, pause and track change
#   - drivetemp loaded now and at boot, so neomaster's fan loop can read the disk's temperature
#     (the CPU's, via_cputemp, loads by itself)
#   - the panel's udev rule (USB 0cd4:1112, group plugdev)
#   - the user in the audio and plugdev groups
set -e
USER_NAME=${1:-${SUDO_USER:-toresbe}}
HERE=$(cd "$(dirname "$0")" && pwd)
say() { printf '  %s\n' "$*"; }

# ------------------------------------------------------------------ packages
PKGS="libturbojpeg0 shairport-sync avahi-daemon alsa-utils ntfs-3g xserver-xorg-core x11-xserver-utils xauth"
missing=""
for p in $PKGS; do dpkg -s "$p" >/dev/null 2>&1 || missing="$missing $p"; done
if [ -n "$missing" ]; then
  say "installing:$missing"
  if ! DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends $missing >/tmp/nm-setup-apt.log 2>&1; then
    # apt refuses everything while another package's dependencies are broken (on Tore's BM5:
    # openchrome-tool against the patched openchrome driver). Install just what is missing
    # with dpkg, without touching the broken package.
    say "apt-get refused (see /tmp/nm-setup-apt.log); installing the missing packages with dpkg"
    dir=$(mktemp -d)
    need=$missing
    for p in $missing; do
      for d in $(apt-cache depends --no-recommends --no-suggests "$p" | awk '/Depends:/ {print $2}' | grep -v '^<'); do
        dpkg -s "$d" >/dev/null 2>&1 || need="$need $d"
      done
    done
    (cd "$dir" && apt-get download -q $need)
    DEBIAN_FRONTEND=noninteractive dpkg -i "$dir"/*.deb
    rm -rf "$dir"
  fi
fi
if systemctl is-enabled shairport-sync >/dev/null 2>&1 || systemctl is-active shairport-sync >/dev/null 2>&1; then
  say "disabling shairport-sync's own service (neomaster runs it)"
  systemctl disable --now shairport-sync >/dev/null 2>&1 || true
fi
systemctl enable --now avahi-daemon >/dev/null 2>&1 || true

# ------------------------------------------------------------------ sound card
CONF=/etc/modprobe.d/neomaster-hda.conf
WANT='options snd-hda-intel bdl_pos_adj=64,64 power_save=0 power_save_controller=N'
if ! grep -qx "$WANT" "$CONF" 2>/dev/null; then
  say "writing $CONF"
  printf '%s\n%s\n%s\n' "# neomaster (tools/deploy): the VT1708 HDA controller needs a bigger bdl_pos_adj, or playback crackles as it starts;" \
    "# no codec power saving, or the DAC pops every time a stream starts and stops" "$WANT" > "$CONF"
fi
# power saving can change live
echo 0 > /sys/module/snd_hda_intel/parameters/power_save 2>/dev/null || true
echo N > /sys/module/snd_hda_intel/parameters/power_save_controller 2>/dev/null || true
if [ "$(cut -d, -f1 /sys/module/snd_hda_intel/parameters/bdl_pos_adj 2>/dev/null)" != 64 ]; then
  say "snd_hda_intel still has the old bdl_pos_adj: it applies after a reboot, or after"
  say "  stop.sh, stopping the user's pipewire/wireplumber, rmmod snd_hda_intel snd_hda_codec_via snd_hda_codec_generic; modprobe snd_hda_intel"
fi

# ------------------------------------------------------------------ disk temperature
LOAD=/etc/modules-load.d/neomaster-drivetemp.conf
if [ "$(cat "$LOAD" 2>/dev/null)" != drivetemp ]; then
  say "writing $LOAD (the fan loop reads the disk's temperature)"
  echo drivetemp > "$LOAD"
fi
modprobe drivetemp 2>/dev/null || say "could not load drivetemp: the fan loop goes without the disk's temperature"

# ------------------------------------------------------------------ panel, groups
RULE=/etc/udev/rules.d/60-neomaster-panel.rules
# libpc2's old rule gives the PC2 to group users, which neomaster's user isn't in: the PC2 then
# can't be opened, and nothing reaches Masterlink. Keep it as a backup, out of udev's way.
OLD_PC2_RULE=/etc/udev/rules.d/50-pc2.rules
if [ -e "$OLD_PC2_RULE" ]; then
  say "moving $OLD_PC2_RULE aside (it gives the PC2 to group users)"
  mv "$OLD_PC2_RULE" "$OLD_PC2_RULE.disabled"
  rm -f "$RULE" # reinstall and re-trigger below
fi
if ! cmp -s "$HERE/60-neomaster-panel.rules" "$RULE"; then
  say "installing $RULE"
  cp "$HERE/60-neomaster-panel.rules" "$RULE"
  udevadm control --reload && udevadm trigger --subsystem-match=usb
fi
for g in audio plugdev; do
  if ! id -nG "$USER_NAME" | tr ' ' '\n' | grep -qx $g; then
    say "adding $USER_NAME to $g (takes effect at the next login)"
    usermod -aG $g "$USER_NAME"
  fi
done
say "box set up"
