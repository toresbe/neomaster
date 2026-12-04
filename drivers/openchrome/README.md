# OpenChrome X driver patches

Patches for Debian's `xserver-xorg-video-openchrome` (upstream 0.6.0), the X
driver the BM5's VIA CX700 uses on bookworm. Stock 0.6.0 crashes at start-up
on the BM5 under bookworm's Xorg 21.1, so patch 0001 is needed to get X
running at all. Neomaster's XRender backend
(`crates/render/src/xrender.rs`) scales cover art and rotates the pointer beam
with Render picture transforms and bilinear filtering. The stock driver gets
those wrong, and under UMS it never used the 3D engine for Render at all.
With the full series, Render composites run on the 3D engine. Background and the wider survey are in
[OpenChrome: unused acceleration on the CX700](https://claude.ai/artifact/KMuJdTNGui9KrX2vXBB76f).

| Patch | What it does | Default |
| --- | --- | --- |
| `0001` | Names the panel's native mode, which the driver generates itself because the BM5's panel has no EDID. Without a name, Xorg 21.1 segfaults in `xf86ProbeOutputModes` | Always on |
| `0002` | EXA composite falls back to software for anything the 3D engine can't draw: picture transforms, convolution filters, RepeatPad/Reflect, repeating pictures that aren't a power of two in size, and masks without a drawable | Always on |
| `0003` | Affine transforms (scale, rotate, skew) with nearest or bilinear filtering on the UniChrome 3D engine | Off; enable with `Option "ExaTransform" "true"` |
| `0004` | Under UMS, recognises offscreen pixmaps as video memory (`exaGetPixmapOffset`; the old check only knew the KMS front buffer, so every composite fell back to software). Lets `MigrationHeuristic` in xorg.conf replace the forced "greedy" | Always on; set `Option "MigrationHeuristic" "always"` |
| `0005` | Under UMS, gives EXA its own block of video memory. EXA pixmaps used to overlap the command queue, sync marker, cursors and Xv buffers | Always on |
| `0006` | H2 composites write destination alpha. Untransformed sources and masks without repeat are clipped to the picture, because xserver 21 no longer clips to the source drawable | Always on |
| `0007` | Saturates colour and alpha in the blend unit (Add wrapped around) | Always on |
| `0008` | Waits for both engines to go idle when the PCI command stream switches between 2D and 3D | Always on |
| `0009` | Breaks nearest-filter ties like pixman (2:1 downscales picked the other texel) | Always on |
| `0010` | Waits for the command queue to drain before each 3D segment in PCI mode. Without it, about 49 of 50 back-to-back composites were lost | Always on |
| `0011` | Sends transformed repeating pictures with the bilinear filter to software (the texture unit doesn't wrap bilinear samples) | Always on |
| `0012` | Draws Render solid-fill pictures (no drawable) as a constant colour, as source or mask, instead of falling back: text with a solid colour, tinted textures, images faded by a solid mask, translucent fills | Always on |
| `0013` | Picks the 2D engine mode for solid fills by bits per pixel, not depth. Depth 24 (the screen and window-format pixmaps) matched no mode, so every fill on them was done in software | Always on |
| `0014` | Before a copy to the screen, waits for IGA2's scanline counter to leave the destination rows, so double-buffered presents don't tear. No DRM means no vblank events; the counter is at 3X5.60/61 | On; `Option "ScanlineWait" "false"` turns it off |
| `0015` | In PCI mode, waits for the command regulator only before 3D vertex data, not before every segment. A fire command that arrives while the previous primitive draws is ignored; state writes are safe to stream | Always on |
| `0016` | Command ring in AGP memory: all 2D and 3D commands go through a ring the regulator fetches by itself, so the CPU no longer runs in lockstep with the engines. Needs the `via_agpring` module | Off; `Option "AGPRing" "true"` |
| `0017` | Sleeps between scanline-counter reads during the tear-free wait | Always on |
| `0018` | Present page flipping on IGA2: flips by rewriting the display start address, which the hardware latches at frame start (tear-free); vblank times from the scanline counter. LeaveVT, also run when X aborts, restores the front buffer and stops the command ring | Off; `Option "PageFlip" "true"` |

**Without 0002,** a transformed source over 400 pixels is drawn as an
unscaled crop of the image. Patches 0001 and 0002 make neomaster render
correctly, with software scaling. Patches 0004-0011 make composites reach
the 3D engine under UMS and draw correctly there. Patch 0003 moves the
scaling to the GPU as well.

Each patch's commit message says what was broken, how it was found, and the
fix. Debug-only builds (logging `PrepareComposite` calls and the VRAM layout)
were used along the way and are not included.

## Status

The full series runs on the BM5 (2026-12-02, as Debian package
`1:0.6.0-5+nm17`; 0001-0011 were `+nm8`, 0012-0013 `+nm9`, 0014 `+nm10`, 0015-0017 `+nm11`, 0018 `+nm16`) with the `via_agpring` module, `Option "AGPRing" "true"` and `Option "PageFlip" "true"`, with `MigrationHeuristic "always"` and `ExaTransform "true"`.
X runs in UMS with EXA. The log shows
`[EXA] Offscreen pixmaps at 0x00641000-0x03800000 (50940 kB)` and
`EXA transformed and bilinear composites enabled`. Neomaster's Render use
goes to the 3D engine: the Add composites of 1024x320 and 90x768 and the
transformed bilinear 640x96.

`test/xformtest.c` compares X Render output with in-process pixman 0.42.2
over 318 cases (identity, 2x scale, 512->160 downscale, 17° rotation, 0.3
skew; nearest and bilinear; Over, Add and Src; with and without an a8 mask;
opaque, alpha and repeating sources). Results on the BM5 with
`MigrationHeuristic "always"`:

- **`ExaTransform` off:** 0 of 318 cases differ from pixman. Untransformed
  composites run on the 3D engine and are exact.
- **`ExaTransform` on:** no gross errors. 88 cases exceed the test's
  threshold (more than 2 levels off outside the edge band), all at precision
  level:
  - bilinear interiors are at most 13 levels off (the hardware's filter
    weights have less precision);
  - nearest with rotation, skew or a non-integer scale picks a neighbouring
    texel for under 1% of pixels (texture coordinate precision);
  - the bilinear edge band differs by up to half a pixel, as described under
    "How 0003 works".
- **droptest** (N back-to-back Add composites of 0x01): exact for N = 1..250.

Timings on the BM5's C7, in ms per composite:

| Composite | 3D engine (`ExaTransform` on) | Software (`ExaTransform` off) | pixman in-process |
| --- | --- | --- | --- |
| 512->160 bilinear Over | 0.64 | 1.36 | 1.29 |
| 512->160 nearest Over | 0.29 | 0.60 | 0.55 |
| 512->160 bilinear Src | 1.40 | 1.27 | 1.21 |
| 256x256 untransformed Over | 0.55 | 0.55 | |

Transformed Over runs about twice as fast as software. Transformed Src still
goes to software in both cases (0003 doesn't accept it for pictures without
repeat). The untransformed Over is on the 3D engine in both columns, at
about 120 Mpixel/s; in-process pixman takes 0.94 ms for it.

The offline harness (`test/run_harness.sh`) was written for 0003 and hasn't
been re-run on the full series. 0007 changes the blend setup words, so its
"untransformed: identical" check should be expected to report a difference
now; xformtest on hardware is the reference.

### Solid colours and fills (0012, 0013)

With 0001-0011 and `"always"`, a neomaster frame still mixed engines.
Logging every `CheckComposite` rejection, `PrepareSolid` failure and EXA
transfer (a debug build, not included) showed three kinds of fallback:
solid-fill sources and masks (text, the tinted beam, faded images),
glyph runs drawn through a temporary A8 picture that the 3D engine can't
render to, and every solid fill on a depth-24 pixmap (the
`viaAccelSetMode` depth/bpp mix-up). Each fallback made EXA copy the back
buffer out of video memory and back. During a 4 s pointer sweep that
was about 1,400 downloads and 2,800 uploads of parts of the 1024x768 buffer,
and about half of Xorg's time went to `memcpy`.

0012 and 0013 fix the driver side. Neomaster sends glyphs without a mask
format, so each glyph composites straight onto the back buffer
(`crates/render/src/xrender.rs`). With all three, the same sweep logs no
fallbacks and no transfers of the back buffer, only first-use glyph
uploads.

`test/solidtest.c` compares solid-fill composites and `FillRectangles` with
pixman on 24- and 32-bit destinations (56 cases: Over and Add with no mask,
an a8 mask, a rotated bilinear ARGB mask and a solid mask; images through a
solid mask; OutReverse; fills with Src, Over and Add). On the BM5 all 56 are
within 3 levels, the 3D blend's double rounding. Inside transformed bilinear
masks the limit is 14, as in xformtest, and their 2-pixel edge band is
skipped. xformtest still has the same 88 precision-level cases and droptest
is exact.

| Composite, 256x256, on the 3D engine | ms |
| --- | --- |
| Solid colour through a rotated bilinear ARGB mask, Add (the beam) | 0.13 |
| Solid colour through an a8 mask, Over (a glyph run) | 0.57 |
| Translucent solid colour, Over (a highlight bar) | 0.23 |

Neomaster's pointer sweep (neomaster#34's one-frame-in-flight renderer, one
panel report every 8 ms), input to screen:

| Driver and heuristic | Frames drawn | Median | p90 |
| --- | --- | --- | --- |
| nm8, `"always"` | 37 fps | 31 ms | 49 ms |
| nm8, `"greedy"` (all software) | 50 fps | 26 ms | 33 ms |
| nm9 (0012, 0013), `"always"` | every report (120/s) | 3.9 ms | 5.7 ms |

Xorg's CPU use during the sweep fell from about 70% to about 30%.

### Tear-free presents (0014)

Neomaster draws into a back buffer and copies the changed rectangles to the
window, at up to the panel's report rate (8 ms). Without DRM there is no
vblank event, so each copy started whenever it was issued. A trace of the
beam position before and after every copy during a pointer sweep showed
about 7% of copies written while the beam scanned the same rows.

IGA2 has a scanline counter: 3X5.60 holds bits 7:0, 3X5.61 bits 2:0, with
bit 7 = vertical retrace and bit 6 = active data. On the BM5 it counts
0-797 at 60 Hz. Before a copy to the screen pixmap, 0014 lets the engines go
idle and waits while the beam is inside the destination rows or up to 16
lines above them. The 2D blit runs top to bottom about six times faster than
the beam, so a copy started outside that band never crosses it.

The vertical blank is only ~30 lines (0.6 ms), so the wait sleeps until
about 3 ms before the beam leaves the band, then polls. It gives up after
25 ms, or if the counter stops (display off). Copies shown on IGA1 don't
wait, because it has no counter.

Same sweep, `"always"`, nm10:

| | Torn copies | Input to screen, median | p90 |
| --- | --- | --- | --- |
| `ScanlineWait` off | 7.4% | 3.9 ms | 5.6 ms |
| `ScanlineWait` on (default) | 0.11% | 4.5 ms | 11 ms |

"Torn" models the blit's progress against the beam, using each copy's
measured duration and the beam position at its start. The remaining cases
are waits that gave up.

### CPU and GPU in parallel (0015-0017, via_agpring)

A profile of Xorg during a neomaster pointer sweep (nm10, blending on)
showed about 70% of its CPU time busy-waiting for the engines:

| Wait | Share of Xorg CPU |
| --- | --- |
| Queue drain and regulator wait before every 3D segment (0010) | 37% |
| Both engines idle at each 2D/3D switch (0008), and before scanline waits | 17% |
| Scanline polling (0014) | 11% |
| 2D register writes | 5% |

**Why 0010 had to wait.** A test build with switchable wait policies settled
it. Waiting for the regulator alone is as exact as the full drain. With no
wait, nearly every composite is lost; waiting only for the queue loses
exactly every second one. The queue fills and the decoder flags no error. A
fire command that reaches the engine while the previous primitive is still
drawing is ignored. 0015 waits only before vertex data.

**Command ring (0016).** The regulator can fetch command streams from AGP
memory itself (the "AGP command" registers in the CX700 manual, used by the
old kernel via DRM driver), stalling on a busy engine instead of the CPU.
Without DRM nothing enables AGP or binds aperture memory. That is the job of
the `via_agpring` module (see `via_agpring/README.md`). The ring protocol
follows the kernel's `via_dma.c`:

- pause blocks on 256-byte boundaries, hooked by rewriting the previous
  pause address;
- an MMIO restart when the regulator has already paused there;
- the jump sequence on wrap;
- small submissions padded to 256 bytes.

Additions found on the box:

- The regulator prefetches, so it sometimes pauses on an old pause address.
  It is restarted towards the tail whenever it is seen paused short of it.
- Waiting for the ring sleeps after a short spin and never gives up.
  Writing the command registers by MMIO while the fetcher runs locks the
  machine; a hung X server can at least be recovered over the network.
- The ring stops with a STOP block when the screen closes.
- `umsAccelInit` refuses to touch the engines if 0x41C bits 30:29 say a
  killed X server left the fetcher running (0xc00e8000 paused in ring mode,
  0x600e8000 stuck). A reboot clears it. Bit 31 alone, which a warm reboot
  can leave behind, is harmless: X starts and the ring works.
- A fetcher that paused before the jump at the end of the ring must be sent
  to the jump again, never to the tail. The tail lies behind it, at the
  start of the ring, and the fetcher would run off the end (it locked up
  after many wraps until this was fixed). It is also left alone while the
  read position shows the jump block, which it does for a while after
  jumping.

Developing this hard-locked the BM5 five times. The causes were pointing the
fetcher at video memory instead of a bound aperture (twice), and an X server
starting while a previous ring was still active (three times). The guard
covers the second; the first can't happen with the module.

Tests on the BM5 with the ring and 2D through it:

- droptest exact for 1-250 back-to-back Adds, including wraps;
- solidtest 56/56;
- xformtest unchanged, so 2D/3D ordering holds;
- over 100k neomaster submissions without a stall.

Same pointer sweep, neomaster with blending:

| | Draw median | Draw p90 | Xorg CPU | Frames/s |
| --- | --- | --- | --- | --- |
| nm10 (0001-0014) | 10.4 ms | 18.2 ms | 39% | 56 |
| 0015 only (MMIO) | 9.6 ms | 16.5 ms | 36% | 56 |
| nm11, `AGPRing` (0015-0017) | 8.1 ms | 16.4 ms | 24% | 57 |

The engines themselves are the limit now. A 256x256 composite takes about
0.58 ms either way, and most of what is left on the CPU is waiting for a
frame's drawing to finish before the tear-free present.

**Batched submissions (0016, nm17).** At first every EXA operation was
committed to the ring on its own: pad to a 256-byte block, align, write the
pause, hook it into the previous block and check whether the fetcher had
stopped. A profile with page flipping (nm16) put most of Xorg's remaining
time in that bookkeeping. Commands are now appended to the ring and
committed together: when the server is about to sleep (a block handler),
before anything waits for the engines, when 16 KB has built up, on wrap,
and when the ring stops. During the sweep Xorg's CPU went from 13% to 9% and
idle time from 37% to 46%, still 60 frames/s. droptest stays exact,
solidtest 56/56, xformtest unchanged, presenttest flips 300/300, and six
back-to-back sweeps ran without a stall.

How fast the engines are (`test/opbench.c`, 1024x768 depth-24 pixmap,
waiting for the engines by reading a pixel back), per destination pixel:

| | ns/pixel |
| --- | --- |
| textured composite at 1:1 (Over or Add, with or without a constant mask) | 8.4-8.8 |
| the same scaled down, 177x177 to 96x96 | about 15.6 |
| rotated 601x101 image, per pixel of its bounding box | about 2.9 |
| translucent solid fill | about 3.7 |
| 2D copy | 3.2-3.8 |

Nearest filtering is no faster than bilinear at 1:1 (not tried otherwise).
A 177x177 cover is 0.28 ms, a full-screen copy 2.5 ms.

A partial neomaster frame during a sweep takes about 4.3 ms from the start of
drawing until the flip is programmed. Over the recorded sweeps (frames under
300k pixels) that fits 0.9-2.0 ms plus 14-21 us per 1000 redrawn pixels
(correlation 0.6-0.8): more than half of a typical frame depends on how much is
redrawn. The message of the commit that tightened the damage says the cost
is mostly per frame; that was wrong.

### Page flipping (0018)

Writing IGA2's display start address (3X5.62[7:1], 63, 64, A3: byte
offset / 8) sets the flip flag 3X5.61 bit 5. The hardware latches the new
address at the next frame start and clears the flag (checked on the box with
a probe). So a flip is a few register writes and is tear-free by
construction: real vsync, not just avoiding the rows being scanned.

With `Option "PageFlip"`, the driver registers Present hooks:

- `get_ust_msc` comes from the scanline counter and the mode's timing.
- vblank events and flip completion come from server timers, a millisecond
  past the target vblank.
- `check_flip` accepts full-screen pixmaps in video memory with the
  screen's pitch.
- `flip` waits for the engines (rendering into the pixmap must be
  finished), then writes the start address clear of the latch point.

The driver holds a reference on each flipped pixmap until a later flip or an
unflip has completed. At server reset or exit, the X server frees
screen-specific privates *before* calling CloseScreen. Present's
CloseScreen then destroys the last flip pixmap it still holds, and EXA's
DestroyPixmap reads its screen-specific pixmap private as it frees the
pixmap: ``dixGetPrivateAddr: Assertion `key->initialized' failed``. That
came from a core dump read with the server's debug symbols. It hit after a
server reset, and also when X was stopped while a client was flipping.
With the driver's reference, that late destroy only drops a reference.

LeaveVT, which the server also calls when it aborts, restores the front
buffer and stops the command ring, so a crash can't leave the regulator
fetching.

`test/presenttest.c` presents two pixmaps in turn and reports whether
Present flipped or copied. On the BM5 it gets 300 flips for 300 frames at
59.95 Hz, twice in a row. A server reset after a flipping client, and a
SIGTERM while a client is flipping, both end cleanly, and flipping works
again in the next server generation.

neomaster (`crates/render`, `render: page flipping with the Present
extension`) presents through Present with two full-frame buffers. Same
pointer sweep, blending on:

| | Frames/s | Xorg CPU |
| --- | --- | --- |
| nm11, `AGPRing`, copies with scanline wait | 57 | 24% |
| nm16, `AGPRing` + `PageFlip` | 60, every frame flipped | 11% |
| nm17, batched ring submissions + `PageFlip` | 60, every frame flipped | 9% |

## Enabling on the BM5

Add both options to the Device section that X already uses. On the BM5
that is `Device "Card0"` in `/etc/X11/xorg.conf`; a separate file in
`xorg.conf.d` isn't picked up when xorg.conf already binds a Device to the
Screen.

```
Section "Device"
    Identifier "Card0"
    Driver     "openchrome"
    # ...existing options...
    Option     "MigrationHeuristic" "always"
    Option     "ExaTransform" "true"
EndSection
```

- `MigrationHeuristic "always"` needs 0004. Stock openchrome forces
  "greedy", and in xserver 21.1's classic EXA, greedy never moves pixmaps
  into video memory, so the 3D engine never sees a Render source.
- `ExaTransform "true"` enables 0003. Without it, transformed and bilinear
  composites go to software and the rest still uses the 3D engine.

Check the result with
`grep -E "EXA|Migration|transformed" /var/log/Xorg.0.log`.

**Rolling back:** the BM5 keeps a copy of the earlier config as
`/etc/X11/xorg.conf.pre-exatransform`. Remove the two options (or copy that
file back) and restart X for software rendering with the patched driver.
To drop the patches too, run
`sudo apt-get install --reinstall xserver-xorg-video-openchrome` and restart
X.

## Why acceleration never worked before

Stock openchrome 0.6.0 under UMS (no openchrome KMS module, as on the BM5)
never ran a Render composite on the 3D engine:

1. The driver forced `MigrationHeuristic "greedy"` and ignored the
   xorg.conf setting. Greedy never migrates pixmaps to video memory on
   xserver 21.1, so EXA fell back to software (0004).
2. Even with pixmaps in video memory, `viaExaIsOffscreen` only recognised
   the KMS front buffer object, so every pixmap still looked like system
   memory (0004).

That fallback hid a stack of bugs in the UMS 3D path, all of which showed up
once composites reached the engine:

3. EXA's pixmap area overlapped the command queue and the driver's other
   buffers, so composites drew in the wrong place or not at all (0005).
4. Destination alpha was never written, and RepeatNone sources weren't
   clipped now that xserver 21 doesn't clip to the source drawable (0006).
5. Add wasn't saturated (0007).
6. The PCI command path didn't wait between 2D blits and 3D composites
   (0008), and dropped 3D commands written while the queue was busy (0010).

Single composites can look right while bursts drop commands, so run the
droptest as well as the pixman comparison after any change.

## The start-up crash (0001)

The BM5's LVDS panel has no DDC channel, so `via_lvds_get_modes` makes the
native mode with `xf86CVTMode()`. On Debian's Xorg 21.1.7 that mode has no
name. `xf86ProbeOutputModes` then calls `strcmp` on the NULL name while
pruning duplicate modes (the inlined `xf86SortModes`), at
`xf86ProbeOutputModes+0x62e` in bookworm's Xorg binary. The fix calls
`xf86SetModeDefaultName()` on the mode. Upstream openchrome main has the
same code.

## How 0003 works

- `via3DEmitQuad` writes each texture's source position as an affine function
  of the destination position and derives per-vertex texture coordinates from
  it.
- The texture unit can only wrap or clamp, and only at the power-of-two
  texture size. So a transformed picture **without repeat** is handled
  differently: the quad is clipped to the region whose samples all fall
  inside the picture (half a texel in for bilinear) and drawn as a triangle
  fan. Outside that region Render's source is transparent. That is only
  equivalent for operators where a transparent source leaves the destination
  alone (Over, OverReverse, Atop, Xor, Add); other operators fall back.
- Compared with pixman, the outermost half pixel of a bilinear picture is left
  out instead of fading to transparent. That only shows when the image is
  opaque right up to its edge.
- Software fallbacks remain for:
  - projective transforms
  - window (non-pixmap) sources
  - pictures over 2048x2048
  - Chrome9 (H6) chips
- Bilinear without mipmaps aliases when shrinking by more than 2x, exactly
  like pixman's bilinear. Neomaster should decode covers near their display
  size.

## Building on the BM5 (bookworm, i386)

```sh
sudo apt-get install build-essential devscripts quilt
sudo apt-get build-dep xserver-xorg-video-openchrome   # needs a deb-src line
apt-get source xserver-xorg-video-openchrome
cd xserver-xorg-video-openchrome-0.6.0
cp ~/neomaster/drivers/openchrome/patches/0*.patch debian/patches/
cat ~/neomaster/drivers/openchrome/patches/series >> debian/patches/series
dch --local +neomaster "Composite transform fixes from neomaster"
dpkg-buildpackage -b -uc -us
sudo dpkg -i ../xserver-xorg-video-openchrome_*+neomaster*_i386.deb
```

Debian's source already carries the GCC 10 `-fno-common` fix. If you build
the plain upstream 0.6.0 tarball instead, configure it with `CFLAGS=-fcommon`.

Then enable the options as described under "Enabling on the BM5".

## Testing on hardware

Run tests over ssh with the panel UI stopped: a 3D engine hang freezes the
box.

1. **Driver mode.** `grep -E "EXA|Migration|transformed" /var/log/Xorg.0.log`
   should show the offscreen pixmap range, `MigrationHeuristic "always"` and
   "[EXA] Enabled EXA acceleration".
2. **xformtest.** Build it on the BM5:

   ```sh
   sudo apt-get install gcc libx11-dev libxrender-dev libpixman-1-dev pkg-config
   gcc -O2 -Wall -o xformtest xformtest.c $(pkg-config --cflags --libs x11 xrender pixman-1) -lm
   ```

   Then run `DISPLAY=:0 ./xformtest` and `DISPLAY=:0 ./xformtest --droptest`,
   with `ExaTransform` off and on. Expect the results under "Status". If the
   output is identical with the option on and off, nothing reached the 3D
   engine.
3. **rendercheck** (`-t tscoords,tmcoords,composite,cacomposite,repeat,blend`)
   is still useful for untransformed operators. Its transform tests use Src,
   so they never exercise 0003.

## Upstream

The X driver has no active upstream. Kevin Brace's main branch was last
touched in 2023, and the freedesktop repos are archived. Patches 0001,
0002 and 0004-0011 are plain bug fixes suitable for Debian (salsa.debian.org/xorg-team/driver/xserver-xorg-video-openchrome)
and the openchrome-devel list. 0001 deserves a Debian bug, since stock
bookworm openchrome can't start on any panel without EDID. 0003 has now
been checked against pixman on hardware and can follow.

`test/` holds the offline harness and `xformtest.c` (see "Testing on
hardware"). For the harness, run
`test/run_harness.sh <unpatched-0.6.0-tree> <patched-tree>` with
`xserver-xorg-dev` and `libpixman-1-dev` installed. Both trees must be
configured first, so that `config.h` exists.
