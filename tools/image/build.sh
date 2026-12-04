#!/bin/bash
# Build a bootable USB image of neomaster for the BeoMaster 5: a trimmed Debian bookworm (i386)
# with a read-only squashfs root, the patched openchrome X driver, the via_agpring module and
# neomaster, started by systemd. Write the result to a USB stick; the BM5's internal disk is
# only ever mounted read-only (for B&O's own font and images, which the image doesn't ship).
#
#   sudo tools/image/build.sh --neomaster PATH/TO/neomaster [--out DIR] [--work DIR]
#
# Needs root, debootstrap, squashfs-tools, grub-pc-bin (grub-install for i386-pc), dosfstools,
# fdisk (sfdisk), e2fsprogs, util-linux (losetup), xz-utils, on an x86 host (i386 chroots run
# natively). See tools/image/README.md for the layout and how it boots.
#
# Environment:
#   MIRROR           Debian mirror for the build (default http://deb.debian.org/debian)
#   SECURITY_MIRROR  (default http://deb.debian.org/debian-security)
#   APT_CA           extra CA certificate for apt inside the chroots (behind a TLS proxy)
#   NM_VERSION       version string shown in the image (default: git describe)
#   DISK_ID          MBR disk identifier, 8 hex digits (default: random)
#   KEEP_WORK=1      keep the chroots after the build
#   DRIVER_CACHE     directory for the built openchrome .deb and via_agpring.ko, kept per kernel
#                    version and patch set; a hit skips the builder chroot
#   NEOMASTER_WAIT   seconds to wait for --neomaster to appear (CI builds it alongside); when
#                    NEOMASTER_WAIT is set, PATH.status must hold the build's exit status
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
SUITE=bookworm
ARCH=i386
KERNEL_PKG=linux-image-686-pae
MIRROR=${MIRROR:-http://deb.debian.org/debian}
SECURITY_MIRROR=${SECURITY_MIRROR:-http://deb.debian.org/debian-security}
NEOMASTER_BIN=
OUT=$REPO/target/image
WORK=
# MiB
BOOT_MIB=128
DATA_MIB=256

while [ $# -gt 0 ]; do
  case $1 in
    --neomaster) NEOMASTER_BIN=$2; shift ;;
    --out) OUT=$2; shift ;;
    --work) WORK=$2; shift ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
    *) echo "unknown option $1 (--help)"; exit 2 ;;
  esac
  shift
done
[ "$(id -u)" = 0 ] || { echo "run as root"; exit 1; }
[ -n "$NEOMASTER_BIN" ] || { echo "--neomaster: an i686 neomaster binary is needed"; exit 2; }
check_neomaster() {
  if [ -n "${NEOMASTER_WAIT:-}" ]; then
    local i=0
    while [ ! -s "$NEOMASTER_BIN.status" ] && [ $i -lt "$NEOMASTER_WAIT" ]; do sleep 2; i=$((i + 2)); done
    [ "$(cat "$NEOMASTER_BIN.status" 2>/dev/null)" = 0 ] || { echo "the neomaster build failed or did not finish"; exit 1; }
  fi
  [ -x "$NEOMASTER_BIN" ] || { echo "no neomaster binary at $NEOMASTER_BIN"; exit 2; }
  file -b "$NEOMASTER_BIN" 2>/dev/null | grep -q "Intel 80386" || { echo "$NEOMASTER_BIN is not an i386 ELF"; exit 2; }
}
[ -n "${NEOMASTER_WAIT:-}" ] || check_neomaster
NM_VERSION=${NM_VERSION:-$(git -C "$REPO" describe --always --dirty 2>/dev/null || echo unknown)}
DISK_ID=${DISK_ID:-$(od -An -N4 -tx4 /dev/urandom | tr -d ' ')}
WORK=${WORK:-$(mktemp -d /var/tmp/nm-image.XXXXXX)}
mkdir -p "$OUT" "$WORK"
ROOT=$WORK/rootfs
BUILDER=$WORK/builder
log() { printf '\n\033[1m== %s\033[0m\n' "$*"; }

# ---------------------------------------------------------------- chroot helpers
MOUNTED=()
LOOP=
cleanup() {
  set +e
  for ((i=${#MOUNTED[@]}-1; i>=0; i--)); do umount -l "${MOUNTED[$i]}" 2>/dev/null; done
  [ -n "$LOOP" ] && losetup -d "$LOOP" 2>/dev/null
  if [ -z "${KEEP_WORK:-}" ]; then rm -rf "$ROOT" "$BUILDER"; fi
}
trap cleanup EXIT

chroot_mounts() {
  local r=$1
  for m in proc sys dev dev/pts; do
    mkdir -p "$r/$m"
    case $m in
      proc) mount -t proc proc "$r/proc" ;;
      sys) mount -t sysfs sys "$r/sys" ;;
      dev) mount --bind /dev "$r/dev" ;;
      dev/pts) mount --bind /dev/pts "$r/dev/pts" ;;
    esac
    MOUNTED+=("$r/$m")
  done
}
chroot_umounts() {
  local r=$1 keep=()
  for m in dev/pts dev sys proc; do umount -l "$r/$m"; done
  for m in "${MOUNTED[@]}"; do case $m in "$r"/*) ;; *) keep+=("$m") ;; esac; done
  MOUNTED=("${keep[@]}")
}
in_chroot() {
  local r=$1; shift
  LC_ALL=C.UTF-8 DEBIAN_FRONTEND=noninteractive DEBCONF_NONINTERACTIVE_SEEN=true \
    chroot "$r" /usr/bin/env PATH=/usr/sbin:/usr/bin:/sbin:/bin "$@"
}
apt_setup() {
  local r=$1 src=${2:-}
  cat > "$r/etc/apt/sources.list" <<EOF
deb $MIRROR $SUITE main
deb $MIRROR $SUITE-updates main
deb $SECURITY_MIRROR $SUITE-security main
EOF
  if [ -n "$src" ]; then sed 's/^deb /deb-src /' "$r/etc/apt/sources.list" >> "$r/etc/apt/sources.list"; fi
  if [ -n "${APT_CA:-}" ]; then
    cp "$APT_CA" "$r/etc/apt/nm-build-ca.crt"
    echo 'Acquire::https::CaInfo "/etc/apt/nm-build-ca.crt";' > "$r/etc/apt/apt.conf.d/99nm-build-ca"
  fi
  printf '#!/bin/sh\nexit 101\n' > "$r/usr/sbin/policy-rc.d"; chmod +x "$r/usr/sbin/policy-rc.d"
  echo 'APT::Install-Recommends "false";' > "$r/etc/apt/apt.conf.d/90nm-no-recommends"
  in_chroot "$r" apt-get update -q
}

# ---------------------------------------------------------------- 1. root file system
PKGS=(
  # boot and base system
  "$KERNEL_PKG" initramfs-tools busybox systemd-sysv udev kmod dbus
  e2fsprogs fdisk util-linux procps less iproute2 iputils-ping
  systemd-resolved systemd-timesyncd ca-certificates openssh-server
  # X: a bare server; the openchrome driver comes from the builder below
  xserver-xorg-core xauth
  # neomaster and the programs it runs
  libasound2 libturbojpeg0 alsa-utils shairport-sync avahi-daemon libnss-mdns
  # B&O's font and images, read from the internal Windows disk
  ntfs-3g libhivex-bin
)
log "debootstrap $SUITE $ARCH into $ROOT"
debootstrap --arch=$ARCH --variant=minbase "$SUITE" "$ROOT" "$MIRROR"
chroot_mounts "$ROOT"
apt_setup "$ROOT"
mkdir -p "$ROOT/etc/initramfs-tools/conf.d"
# Nothing to resume from; never look at the internal disk's swap.
echo RESUME=none > "$ROOT/etc/initramfs-tools/conf.d/resume"
log "installing packages"
in_chroot "$ROOT" apt-get install -y -q "${PKGS[@]}"
# systemd-resolved just made /etc/resolv.conf a link into /run, which is empty in the chroot. Use
# the host's resolver until the end of the build (the link is put back under "configuring").
rm -f "$ROOT/etc/resolv.conf"; cp -L /etc/resolv.conf "$ROOT/etc/resolv.conf"
KVER=$(basename "$(ls -d "$ROOT"/lib/modules/* | sort -V | tail -1)")
echo "kernel $KVER"

# ---------------------------------------------------------------- 2. builder: openchrome, via_agpring
DRIVERS=$WORK/drivers
mkdir -p "$DRIVERS"
DRIVER_KEY=$KVER-$(cat "$REPO"/drivers/openchrome/patches/* "$REPO"/drivers/openchrome/via_agpring/* | sha256sum | cut -c1-16)
if [ -n "${DRIVER_CACHE:-}" ] && ls "$DRIVER_CACHE/$DRIVER_KEY"/xserver-xorg-video-openchrome_*.deb "$DRIVER_CACHE/$DRIVER_KEY/via_agpring.ko" >/dev/null 2>&1; then
  log "openchrome and via_agpring from the cache ($DRIVER_KEY)"
  cp "$DRIVER_CACHE/$DRIVER_KEY"/* "$DRIVERS/"
else
log "debootstrap the builder chroot"
debootstrap --arch=$ARCH --variant=buildd "$SUITE" "$BUILDER" "$MIRROR"
chroot_mounts "$BUILDER"
apt_setup "$BUILDER" src
in_chroot "$BUILDER" apt-get install -y -q devscripts quilt fakeroot "linux-headers-$KVER"
in_chroot "$BUILDER" apt-get build-dep -y -q xserver-xorg-video-openchrome
mkdir -p "$BUILDER/build/patches" "$BUILDER/build/via_agpring"
cp "$REPO"/drivers/openchrome/patches/* "$BUILDER/build/patches/"
cp "$REPO"/drivers/openchrome/via_agpring/{Makefile,via_agpring.c} "$BUILDER/build/via_agpring/"
log "building the patched openchrome driver"
in_chroot "$BUILDER" sh -ec '
  cd /build && apt-get source -q xserver-xorg-video-openchrome
  cd xserver-xorg-video-openchrome-*/
  cp /build/patches/0*.patch debian/patches/
  cat /build/patches/series >> debian/patches/series
  DEBEMAIL=neomaster@localhost DEBFULLNAME=neomaster dch --local +neomaster "Patches from neomaster drivers/openchrome"
  dpkg-buildpackage -b -uc -us -j$(nproc) >/build/openchrome-build.log 2>&1 || { tail -50 /build/openchrome-build.log; exit 1; }
  ls -l /build/*.deb'
log "building via_agpring for $KVER"
in_chroot "$BUILDER" make -C "/usr/src/linux-headers-$KVER" M=/build/via_agpring modules
chroot_umounts "$BUILDER"
cp "$BUILDER"/build/xserver-xorg-video-openchrome_*.deb "$BUILDER/build/via_agpring/via_agpring.ko" "$DRIVERS/"
if [ -n "${DRIVER_CACHE:-}" ]; then
  rm -rf "$DRIVER_CACHE"; mkdir -p "$DRIVER_CACHE/$DRIVER_KEY"; cp "$DRIVERS"/* "$DRIVER_CACHE/$DRIVER_KEY/"
fi
fi

# ---------------------------------------------------------------- 3. into the image
log "installing the driver, the module and neomaster"
mkdir -p "$ROOT/tmp/debs"
check_neomaster
cp "$DRIVERS"/xserver-xorg-video-openchrome_*.deb "$ROOT/tmp/debs/"
in_chroot "$ROOT" sh -ec 'apt-get install -y -q /tmp/debs/xserver-xorg-video-openchrome_*.deb && apt-mark hold xserver-xorg-video-openchrome'
rm -rf "$ROOT/tmp/debs"
install -D -m644 "$DRIVERS/via_agpring.ko" "$ROOT/lib/modules/$KVER/extra/via_agpring.ko"
in_chroot "$ROOT" depmod -a "$KVER"
install -D -m755 "$NEOMASTER_BIN" "$ROOT/usr/bin/neomaster"
echo "neomaster needs:"; readelf -d "$NEOMASTER_BIN" | awk '/NEEDED/ {print "  " $NF}'
missing=$(in_chroot "$ROOT" ldd /usr/bin/neomaster | grep 'not found' || true)
[ -z "$missing" ] || { echo "libraries missing from the image:"; echo "$missing"; exit 1; }

log "configuring the system"
cp -a "$HERE/rootfs/." "$ROOT/"
install -D -m644 "$REPO/tools/udev/60-neomaster-panel.rules" "$ROOT/etc/udev/rules.d/60-neomaster-panel.rules"
chmod 755 "$ROOT"/usr/local/lib/neomaster/* "$ROOT"/etc/initramfs-tools/scripts/init-bottom/neomaster "$ROOT"/etc/initramfs-tools/hooks/neomaster
echo beomaster5 > "$ROOT/etc/hostname"
printf '127.0.0.1\tlocalhost\n127.0.1.1\tbeomaster5\n::1\t\tlocalhost ip6-localhost ip6-loopback\n' > "$ROOT/etc/hosts"
cat > "$ROOT/etc/fstab" <<EOF
# The root is a read-only squashfs under a RAM overlay, and /data (partition 3) is mounted by the
# initramfs (tools/image/rootfs/etc/initramfs-tools/scripts/init-bottom/neomaster).
PARTUUID=$DISK_ID-01  /boot  vfat   ro,nofail,fmask=0133,dmask=0022  0 0
tmpfs                  /tmp   tmpfs  mode=1777,nosuid,nodev,size=128m  0 0
EOF
cat > "$ROOT/etc/neomaster-image" <<EOF
NM_VERSION=$NM_VERSION
BUILD_DATE=$(date -u +%Y-%m-%dT%H:%M:%SZ)
DEBIAN=$SUITE
KERNEL=$KVER
EOF
in_chroot "$ROOT" sh -ec '
  useradd --system --home-dir /data/neomaster --no-create-home --shell /usr/sbin/nologin \
    --groups audio,plugdev,video neomaster
  passwd -l root
  systemctl enable systemd-networkd systemd-resolved systemd-timesyncd avahi-daemon neomaster.service \
    nm-ssh-hostkeys.service nm-prepare.service
  systemctl disable shairport-sync   # neomaster runs its own copy
  systemctl enable ssh.service       # runs only when /boot/authorized_keys exists (drop-in)
  systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target \
    systemd-networkd-wait-online.service apt-daily.timer apt-daily-upgrade.timer e2scrub_reap.service e2scrub_all.timer
  rm -f /etc/ssh/ssh_host_*
  : > /etc/machine-id
  rm -f /var/lib/dbus/machine-id
  update-initramfs -u -k all'
in_chroot "$ROOT" sh -c "ln -sf /run/systemd/resolve/stub-resolv.conf /etc/resolv.conf"

log "trimming"
rm -f "$ROOT/usr/sbin/policy-rc.d" "$ROOT/etc/apt/nm-build-ca.crt" "$ROOT/etc/apt/apt.conf.d/99nm-build-ca"
cat > "$ROOT/etc/apt/sources.list" <<EOF
deb http://deb.debian.org/debian $SUITE main
deb http://deb.debian.org/debian $SUITE-updates main
deb http://deb.debian.org/debian-security $SUITE-security main
EOF
in_chroot "$ROOT" apt-get clean
rm -rf "$ROOT"/var/lib/apt/lists/* "$ROOT"/var/cache/apt/*.bin "$ROOT"/var/log/*.log "$ROOT"/var/log/apt/* \
  "$ROOT"/usr/share/doc/* "$ROOT"/usr/share/man/* "$ROOT"/usr/share/info/* "$ROOT"/tmp/* "$ROOT"/root/.bash_history
find "$ROOT/usr/share/locale" -mindepth 1 -maxdepth 1 ! -name 'locale.alias' -exec rm -rf {} +
mkdir -p "$ROOT/data" "$ROOT/media/root-ro" "$ROOT/media/root-rw" "$ROOT/mnt/bm5-win"
chroot_umounts "$ROOT"

# ---------------------------------------------------------------- 4. the disk image
log "squashfs"
SQ=$WORK/root.squashfs
rm -f "$SQ"
# /boot lives on partition 1; the copies in the squashfs would only take space.
# zstd: several times faster to build than xz, and much faster for the C7 to read at boot, for
# a slightly bigger root.
mksquashfs "$ROOT" "$SQ" -comp zstd -Xcompression-level 15 -noappend -wildcards -e 'boot/*' -quiet
SQ_MIB=$(( ($(stat -c %s "$SQ") + 1048575) / 1048576 ))
ROOT_MIB=$(( SQ_MIB + SQ_MIB / 4 + 16 ))   # room for a bigger root in place later
IMG_MIB=$(( 1 + BOOT_MIB + ROOT_MIB + DATA_MIB ))
NAME=neomaster-bm5-$NM_VERSION
IMG=$OUT/$NAME.img
log "image $IMG: boot $BOOT_MIB MiB, root $ROOT_MIB MiB (squashfs $SQ_MIB MiB), data $DATA_MIB MiB"
rm -f "$IMG"
truncate -s "${IMG_MIB}M" "$IMG"
sfdisk -q "$IMG" <<EOF
label: dos
label-id: 0x$DISK_ID
unit: sectors

start=2048, size=$((BOOT_MIB*2048)), type=c, bootable
size=$((ROOT_MIB*2048)), type=83
size=$((DATA_MIB*2048)), type=83
EOF
LOOP=$(losetup --find --show --partscan "$IMG")
udevadm settle 2>/dev/null || true
for p in 1 2 3; do [ -b "${LOOP}p$p" ] || { sleep 1; partx -u "$LOOP" 2>/dev/null || true; }; done
mkfs.vfat -n NEOMASTER -F 32 "${LOOP}p1" >/dev/null
dd if="$SQ" of="${LOOP}p2" bs=4M conv=fsync status=none
# With a journal: the BM5's power is cut without a shutdown.
mkfs.ext4 -q -F -L nm-data -m 1 "${LOOP}p3"

BOOTMNT=$WORK/bootmnt
mkdir -p "$BOOTMNT"
mount "${LOOP}p1" "$BOOTMNT"; MOUNTED+=("$BOOTMNT")
cp "$ROOT/boot/vmlinuz-$KVER" "$BOOTMNT/vmlinuz"
cp "$ROOT/boot/initrd.img-$KVER" "$BOOTMNT/initrd.img"
grub-install --target=i386-pc --boot-directory="$BOOTMNT/boot" --modules="part_msdos fat" \
  --no-floppy --force "$LOOP"
CMDLINE="root=PARTUUID=$DISK_ID-02 rootfstype=squashfs ro nm.data=PARTUUID=$DISK_ID-03"
cat > "$BOOTMNT/boot/grub/grub.cfg" <<EOF
# neomaster $NM_VERSION for the BeoMaster 5 (tools/image in github.com/toresbe/neomaster)
set timeout=1
set default=0
serial --unit=0 --speed=115200
terminal_input console serial
terminal_output console serial
menuentry "neomaster $NM_VERSION" {
  linux /vmlinuz $CMDLINE quiet loglevel=3 console=ttyS0,115200 console=tty1
  initrd /initrd.img
}
menuentry "neomaster (log to screen)" {
  linux /vmlinuz $CMDLINE console=ttyS0,115200 console=tty1 systemd.show_status=1 systemd.journald.forward_to_console=1
  initrd /initrd.img
}
EOF
cp "$HERE/boot/README.txt" "$HERE/boot/neomaster.env.example" "$BOOTMNT/"
sed "s/@VERSION@/$NM_VERSION/" -i "$BOOTMNT/README.txt"
umount "$BOOTMNT"; unset 'MOUNTED[${#MOUNTED[@]}-1]'
losetup -d "$LOOP"; LOOP=

log "compressing"
xz -T0 -6 -k -f "$IMG"
( cd "$OUT" && sha256sum "$NAME.img.xz" > "$NAME.img.xz.sha256" )
ls -l "$OUT"
echo "$IMG" > "$OUT/LATEST"
log "done: $IMG.xz"
