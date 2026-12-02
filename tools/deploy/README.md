# Deploying to the BeoMaster 5

```sh
tools/deploy/deploy.sh                      # build, copy, set up the box, restart neomaster
tools/deploy/deploy.sh --no-setup           # just the binary and launch scripts
tools/deploy/deploy.sh --host user@bm5 --build native
```

| File | On the box | What it does |
|---|---|---|
| `deploy.sh` | | builds the i686 binary, copies everything, runs `setup.sh`, restarts |
| `box/run.sh` | `~/neomaster/run.sh` | starts neomaster (and X if none runs): real panel and PC2, link source role, debug TCP on 7155, log in `~/neomaster/neomaster.log` |
| `box/wheel-lab.sh` | `~/neomaster/` | not installed by `deploy.sh`: runs `bin/neomaster-wheel-lab --sim --panel --wheel-lab` in place of the normal neomaster (menu-wheel motion models, LEFT / RIGHT cycle them) and starts the normal one again after 45 minutes or `wheel-lab.sh stop` |
| `box/start-x.sh`, `box/stop.sh` | `~/neomaster/` | bare Xorg on vt7; `stop.sh` stops neomaster, `stop.sh all` X too |
| `box/setup.sh` | `~/neomaster/setup/` | idempotent root set-up: packages (shairport-sync for AirPlay, avahi, alsa-utils, ntfs-3g), shairport-sync's own service off, the sound card fix below, `drivetemp` at boot (the disk's temperature for the fan loop), the panel's udev rule, the `audio` and `plugdev` groups |

The old binary is kept next to the new one as `bin/neomaster.<revision>`; `bin/REVISION` says
which revision runs. `~/neomaster/ma.env` (`MA_URL`, `MA_TOKEN`) is not deployed: it holds the
Music Assistant token and is made by hand.

## The sound card fix

The BM5's onboard HDA controller (VIA VT82xx, card `VT82xx`) misreports its DMA position. The
kernel says so once (`snd_hda_intel ...: IRQ timing workaround is activated for card #1. Suggest
a bigger bdl_pos_adj.`), and playback crackles for a moment every time it starts: heard on
N.MUSIC and AirPlay on 30 Nov 2026, gone with `options snd-hda-intel bdl_pos_adj=64,64` in
`/etc/modprobe.d/neomaster-hda.conf`. `setup.sh` writes the file; the driver takes it at the next
boot or module reload (`setup.sh` prints the reload steps when the running value is old).

The same file turns off the codec's power saving (`power_save=0 power_save_controller=N`;
Debian's default powers the codec down 1 s after a stream stops), which made the DAC pop every
time a source started, paused or changed track. `setup.sh` also sets it live.
