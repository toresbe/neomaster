# An LG webOS TV as N.MUSIC's now-playing screen

When N.MUSIC starts on the BeoMaster 5, neomaster can put what plays (cover, title, artist,
album, progress) full-screen on an LG webOS TV, and hand the TV back when N.MUSIC stops.
Built for an LG G6 (2026, webOS, rooted with the Homebrew Channel) that feeds a BeoSystem 3
by TOSLINK; nothing here needs root except installing an unsigned app.

## How it fits together

| Part | Where | What it does |
|---|---|---|
| Now-playing app | `tv/webos-nowplaying/` | A webOS web app. Talks to Music Assistant's websocket API itself, follows the BM5's queue (`queue_updated`, `queue_time_updated`), loads covers from `/imageproxy`. Plays no sound. |
| TV actor | `crates/neomaster/src/tv_actor.rs` | Wakes the TV (Wake-on-LAN) and launches the app over SSAP when N.MUSIC starts; hands the TV back when it stops. |
| `lgtv` crate | `crates/lgtv` | Wake-on-LAN, SSAP (wss on 3001 with the TV's self-signed certificate pinned on first use, plain 3000 as a fallback), and the show/hide policy. |

The app gets Music Assistant's URL, the token and the queue id as **launch parameters** from
neomaster, so the IPK holds no secrets. It keeps the last ones in its local storage, so it also
works when started from the TV's home screen.

### When the TV is used and handed back

* N.MUSIC starts (selected on the panel or by a Beo4, or, as a link source, when the room's
  master connects us): if the TV is off (unreachable, or in quick-start standby), it is woken; the
  app is launched. The app in front before is remembered.
* N.MUSIC stops (another source, standby, or the room takes the link elsewhere, e.g. the
  BeoSystem 3 switching to TV): after `hide_delay_s` (5 s, so a quick source change does not flash
  the TV), and only if the now-playing app is still in front:
  * a TV neomaster woke goes back to standby;
  * a TV that was on goes back to the app that was in front (HDMI input, live TV, ...);
  * if someone picked something else on the TV meanwhile, it is left alone.

The app plays no audio, so the TV's audio return (TOSLINK to the BeoSystem 3) stays silent and
the master's source never changes. Home Assistant has no automation on the TV turning on (checked
2026-12-03), and the TV has no CEC link to the BeoSystem 3.

### The BM5's font

BeoFont.ttf is B&O's and is not in this repository or the IPK. The TV actor reads it from
`$NEOMASTER_STOCK_ASSETS` (the BM5's Windows disk, as the panel does), serves it on
`font_port` (8931; `GET /BeoFont.ttf`, nothing else), and passes its URL to the app as
`font_url`. Without it the app uses the TV's sans-serif.

### OLED care

The layout drifts by up to about 12 px every minute, the cover's blurred backdrop is dimmed, a
paused queue fades the text to 45%, and after five minutes without playback the screen goes
black. `appinfo.json` asks for the gallery-style screensaver (`screenSaverProperties.preferredType
3`): webOS dims a non-video app after 30 minutes and there is no supported way to stop it.

## Setting it up

1. **TV:** turn on *Turn on via Wi-Fi* / *Turn on via LAN* so Wake-on-LAN works (its place in the
   settings moves between models; the settings search finds it).
2. **Network:** the BM5 must reach the TV on TCP 3001. Wake-on-LAN broadcasts stay on their own
   subnet: put the TV on the BM5's subnet, or set `wol_broadcast` to the TV subnet's directed
   broadcast and let the router forward it to UDP 9.
3. **App:** `tv/webos-nowplaying/package.sh` builds `no.toresbe.neomaster.nowplaying_<ver>_all.ipk`
   (no webOS SDK needed). Install it with webOS Dev Manager or `ares-install`, or on the rooted
   TV over SSH:

   ```sh
   scp no.toresbe.neomaster.nowplaying_0.1.0_all.ipk root@<tv>:/tmp/
   ssh root@<tv> luna-send-pub -i -f luna://com.webos.appInstallService/dev/install \
     '{"id":"com.ares.defaultName","ipkUrl":"/tmp/no.toresbe.neomaster.nowplaying_0.1.0_all.ipk","subscribe":true}'
   ```

4. **Settings file** (`[tv]`, not in the stock menu):

   ```toml
   [tv]
   host = "192.168.42.108"
   mac = "8c:2a:c1:17:a4:3c"
   wol_broadcast = "255.255.255.255"   # or e.g. "192.168.42.255" across subnets
   app_id = "no.toresbe.neomaster.nowplaying"
   wake = true                          # false: show only when the TV is already on
   hide_delay_s = 5
   pairing_file = ""                    # default: <data dir>/lgtv.json
   font_port = 8931                     # serve BeoFont.ttf to the app; 0 = don't
   ```

5. **Pairing:** the first time neomaster (or the `lgtv` tool) talks to the TV, the TV asks to allow
   it; accept with the remote. The key and the TV's certificate fingerprint go to `lgtv.json`
   (mode 0600). If the TV's certificate changes (factory reset), delete `cert_sha256` there.

### Trying it by hand

```sh
cargo build --release --target i686-unknown-linux-gnu -p lgtv --example lgtv
LGTV_PAIRING=/var/lib/neomaster/lgtv.json lgtv 192.168.42.108 state
lgtv 192.168.42.108 launch no.toresbe.neomaster.nowplaying '{"ma_url":"http://192.168.2.238:8095","queue_id":"up2f848158"}'
lgtv 192.168.42.108 wake 8c:2a:c1:17:a4:3c 192.168.42.255
```

The app also runs in a desktop browser for layout work:
`tv/webos-nowplaying/app/index.html?ma_url=http://192.168.2.238:8095&ma_token=…&queue_id=…`.

Remote keys in the app: OK / PLAY / PAUSE play-pause the BM5's queue, ⏩ / ⏪ (or right / left)
step tracks, BACK closes the app.
