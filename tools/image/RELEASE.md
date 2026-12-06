A bootable USB image of neomaster for the Bang & Olufsen BeoMaster 5.

1. Download `neomaster-bm5-*.img.xz` and write it to a USB stick of 1 GB or more with
   [balenaEtcher](https://etcher.balena.io/) or Raspberry Pi Imager (both take the `.xz` as it is),
   or `xzcat neomaster-bm5-*.img.xz | sudo dd of=/dev/sdX bs=4M conv=fsync`.
2. Optional: on the stick's NEOMASTER partition, copy `neomaster.env.example` to `neomaster.env`
   and fill in your Music Assistant server.
3. Plug the stick into the BeoMaster 5 and choose it as the boot device in the BIOS.

The stick never writes to the BeoMaster's internal disk. Remove it and the BeoMaster boots its own
software again. See [tools/image/README.md](https://github.com/toresbe/neomaster/blob/master/tools/image/README.md).
