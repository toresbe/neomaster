# USB image for the BeoMaster 5

A bootable USB stick image that runs neomaster on a BeoMaster 5 without touching its internal
disk. Write it to a stick, pick the stick in the BIOS boot menu, and the BM5 boots straight into
neomaster. Take the stick out and the BM5 boots B&O's own software as before.

The image is a trimmed Debian bookworm (i386) with the patched openchrome X driver
(`drivers/openchrome`), the `via_agpring` module, shairport-sync for AirPlay and neomaster,
started by systemd. There is no login manager or desktop.

## Getting an image

The **USB image** workflow (`.github/workflows/image.yml`) builds one on every change to
`tools/image` or `drivers/openchrome`, and on demand (Actions › USB image › Run workflow). The
image is the run's `neomaster-bm5-image` artifact. A tag `v*` attaches it to a GitHub release.

To build one locally (Debian or Ubuntu on x86; about 15 minutes):

```sh
printf 'FROM --platform=linux/386 rust:1-bookworm\nRUN apt-get update && apt-get install -y --no-install-recommends libasound2-dev libturbojpeg0-dev pkg-config\n' \
  | docker build --platform linux/386 -t neomaster-i686-build -
docker run --rm --platform linux/386 --user "$(id -u):$(id -g)" -v "$PWD:/src" -w /src \
  -e CARGO_HOME=/src/target/i686-docker/cargo-home -e CARGO_TARGET_DIR=/src/target/i686-docker \
  neomaster-i686-build cargo build --release -p neomaster
sudo apt-get install debootstrap debian-archive-keyring squashfs-tools grub-pc-bin dosfstools fdisk e2fsprogs xz-utils mtools qemu-system-x86
sudo tools/image/build.sh --neomaster target/i686-docker/release/neomaster --out target/image
tools/image/qemu-test.sh target/image/neomaster-bm5-*.img      # boots it in QEMU and checks it
```

The neomaster binary must be built against bookworm's glibc, as above or with
`tools/deploy/deploy.sh` (a `rust:1-bookworm` container), not a newer distribution's cross
toolchain.

## Writing it to a stick

Any stick of 1 GB or more. [balenaEtcher](https://etcher.balena.io/) and Raspberry Pi Imager take
the `.img.xz` as it is. On Linux:

```sh
xzcat neomaster-bm5-*.img.xz | sudo dd of=/dev/sdX bs=4M conv=fsync
```

The stick's first partition (`NEOMASTER`, FAT32) can be read and written from any computer:

| File | What it does |
| --- | --- |
| `neomaster.env` | Settings: Music Assistant address and token, Masterlink role, extra options. Copy `neomaster.env.example` and edit it. Values here win over the panel's settings |
| `authorized_keys` | SSH public keys. With this file present, SSH runs and accepts these keys for root. There are no passwords |

## Layout and boot

| Partition | Contents |
| --- | --- |
| 1, FAT32 `NEOMASTER`, 128 MiB, bootable | GRUB (i386-pc, in the MBR), `vmlinuz`, `initrd.img`, the owner's files above. Mounted read-only at `/boot` |
| 2, squashfs | The root file system, read-only. Room for a bigger one later |
| 3, ext4 `nm-data` | `/data`: neomaster's settings and radio presets (`/data/neomaster`), SSH host keys, the machine id, the journal. Grows to fill the stick on the first boot |

The disk has an MBR (DOS) partition table: the BM5's BIOS is legacy-only. Each build gets its own
random disk id, and the kernel finds its partitions by `PARTUUID`, so nothing else on the machine
is mistaken for them.

The initramfs script `rootfs/etc/initramfs-tools/scripts/init-bottom/neomaster` sets up the root:

- the squashfs under an overlay whose upper layer is RAM (tmpfs), so the system can write where it
  expects to and every change is gone at the next boot;
- partition 3 checked with `e2fsck -p` and mounted at `/data`. On the first boot it is grown to
  the end of the stick first;
- the machine id from `/data/machine-id`, and `/var/log/journal` bound to `/data/log/journal`.

Pulling the power is safe: only `/data` is written, and ext4's journal covers it.

Then systemd starts:

- `nm-prepare.service`: copies `neomaster.env` from the stick, and looks for B&O's font and images
  on the BM5's NTFS partitions. The partition that has them stays mounted **read-only**
  (`ntfs-3g -o ro`) at `/mnt/bm5-win`, and neomaster gets `NEOMASTER_STOCK_ASSETS`. The image ships
  no B&O files; without the internal disk, neomaster uses its bundled font and images.
- The first time, if neomaster has no settings file yet, `nm-prepare` also makes one from the
  stock software's own settings in the Windows registry
  (`rootfs/usr/local/lib/neomaster/import-stock-settings`, read with `hivexget` from the
  read-only mount). It carries over:

  | neomaster setting | From (`NTUSER.DAT`, `Software\Bang & Olufsen\...`) |
  | --- | --- |
  | `roles.audio_master`, `roles.am_option` | `Beolink PC\SystemConfiguration`: 7 = source center, 5/4/6/9/10 = audio master with AM OPTION 0/1/2/5/6 |
  | `roles.delay` | `BeoSound5\Settings\Delay` |
  | `system.ir_timeout` | `BeoSound5\Settings\SourceCenterIRTimeout` |
  | `system.language` | `BeoPlayer\Behaviour\BeoLanguage` (ENG, DAN, ...) |
  | `idle.active_playback_timeout_h` | `BeoSound5\Features\ActivePlaybackTimeOut` |
  | `service.n_radio_buffer`, `service.disable_mots` | `BeoSound5\Settings\NMMPlayerNRadioBufferTime`, `BeoSound5\MOTS\DisableMOTS` |
  | `link.start_volume`, `bass`, `treble`, `loudness` | `Beolink PC\DefaultVolume`, `DefaultBass`, `DefaultTreble`, `DefaultLoudness` |
  | `network.host_name` | the Windows computer name (`SYSTEM` hive) |

  Values outside their range are left at neomaster's defaults. It runs once (a marker in
  `/data/neomaster/.config/neomaster`); after that the panel's settings are kept, and
  `neomaster.env` still wins over both.
- `nm-xorg.service`: Xorg on vt7. On the BM5's CX700 (PCI 1106:3157) it loads `via_agpring` and
  uses `/etc/X11/neomaster-bm5.conf` (openchrome with `MigrationHeuristic always`,
  `ExaTransform`, `AGPRing`, `PageFlip`). Elsewhere, such as QEMU, Xorg configures itself. It is
  never sent SIGKILL: an X server killed while the AGP command ring runs leaves the regulator
  fetching, and the next one refuses to start until a reboot.
- `neomaster.service`: `neomaster --sim --panel --usb --debug` as the `neomaster` user, with
  `HOME=/data/neomaster`, restarted if it exits. Defaults are in `/etc/default/neomaster`; the
  debug socket is `/run/neomaster/debug.sock`.

Also set up as on the bench BM5 (`tools/deploy/box/setup.sh`): the HDA `bdl_pos_adj` and power
saving fix, `drivetemp`, the panel and PC2 udev rule. Networking is systemd-networkd with DHCP on
any wired port; avahi answers mDNS. Sleep targets are masked.

## Testing

`qemu-test.sh` boots a copy of the image (grown to 2 GiB) as a USB stick in `qemu-system-i386`,
with every log line on the serial port. It checks that neomaster and the X server start and stay up
for a minute with no failed units, and that `/data` grew. It leaves `screen.png`, a screenshot of
the panel UI, and `serial.txt` in the output directory. QEMU has no CX700, so this tests the
system around neomaster, not the openchrome driver; that still needs a BM5.

## Not done yet

- A first-boot screen on the panel for the network and Music Assistant (the Masterlink role comes
  from the stock settings, when the internal disk has them).
- Source names (`roles.names`) and the Music Assistant address are not imported: the stock
  software has no Music Assistant, and how its `Saved*SourceName` values map to slots isn't
  decoded yet.
- Updates in place. Partition 2 has room for a bigger root, but for now a new version means
  writing the stick again (settings on `/data` are lost with it).
- Boot time from a stick on the BM5 has not been measured.
