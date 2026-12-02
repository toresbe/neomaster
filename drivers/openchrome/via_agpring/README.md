# via_agpring

A small kernel module that gives openchrome's `AGPRing` option (patch 0016) a
command ring in AGP memory.

The CX700's command regulator can fetch command streams from memory by
itself, as an AGP bus master. Nobody sets that up without DRM. Debian's
kernel has the `agpgart-via` backend but not `/dev/agpgart`, which needs
`CONFIG_DRM_LEGACY`. So nothing enables AGP or binds memory into the
aperture, and fetching from anywhere else locks the machine.

On load the module:

1. acquires the AGP bridge and enables AGP (8x on the BM5);
2. allocates `pages` pages (default 64, 256 KiB) and binds them at the start
   of the aperture (bus address 0xd0000000 on the BM5);
3. offers them as `/dev/via_agpring`: `read()` gives
   `bus=0x... size=0x... mode=0x...`, and `mmap()` maps the pages
   write-combined.

## Build and install on the BM5

Needs `linux-headers-$(uname -r)`. apt on the box is held up by the
`openchrome-tool` / `+nm` version conflict, so `apt-get download` the
headers, `-common`, `linux-kbuild-6.1` and `linux-compiler-gcc-12-x86`, then
`dpkg -i` them.

```sh
make -C /lib/modules/$(uname -r)/build M=$PWD modules
sudo install -D -m644 via_agpring.ko /lib/modules/$(uname -r)/extra/via_agpring.ko
sudo depmod -a
echo via_agpring | sudo tee /etc/modules-load.d/via_agpring.conf
```

Then add `Option "AGPRing" "true"` to the Device section of
`/etc/X11/xorg.conf`. Rebuild the module after each kernel update. Without
the module, the driver logs a warning and sends commands by MMIO.

## Hazards

- Never start an X server while the fetcher is still in ring mode, for
  example after the X server using the ring was killed with SIGKILL. The
  engine's start-up register writes lock the machine. Patch 0016 checks
  0x41C bits 30:29 and refuses with an error. A reboot clears it, and
  `systemctl reboot` over SSH is enough.
- A clean X exit stops the fetcher. `test/crpoke.c` shows the state:
  0x41C = 0x000e8000 when idle, 0xc00e8000 when paused in ring mode.
