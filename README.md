# neomaster
Alternate software for the BeoMaster 5

**neomaster 2** is written in Rust: a Cargo workspace in `crates/` with libpc2's Masterlink and
PC2 layers ported (their capture replays pass byte for byte), a panel driver, an XRender UI, and
`neomaster --sim`, which runs the panel UI in a desktop window. See
[doc/rust-workspace.md](doc/rust-workspace.md) for the layout, how to cross-build for the BM5
(i686) and what is ported. The original C++ neomaster is in the git history; the C++ libpc2
library lives on at [toresbe/libpc2](https://github.com/toresbe/libpc2).

Releases are cut by release-please from Conventional Commit PR titles (`feat:`, `fix:`); see
[doc/releasing.md](doc/releasing.md).

The goal is to replace the excellent but limited software on the Beosound/Beomaster 5,
particularly to re-enable Spotify.

Done so far:

1. ~~Reverse engineer the basics of controlling the Beosound 5 panel~~ Done :)
2. ~~Reverse engineer the PC2 in Audio Master mode~~ Done, first in libpc2 and now in `crates/pc2` and `crates/masterlink`.
3. ~~Obtain IR data from the panel sensor/PC2 and control media with it~~ Done.

Future questions to be resolved include:

1. Can the B&O PC2 of all revisions be configured to operate as an Audio Master in a Beolink system?
2. ~~How does the IR sensor on the Beosound 5 panel actually send its signal?~~ It uses a spare pin on its power wire(!)
