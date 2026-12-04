//! `--sim`: the panel UI in a desktop window. The keyboard stands in for the panel and produces
//! the same raw HID reports the real panel sends, so the core, the panel decoder and the UI run
//! exactly as they will on the BM5. Rendering uses the same XRender backend.
//!
//! Threads: the X11 input thread (blocking on events), the render thread (draws the newest
//! scene), and a small tokio runtime for the core.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bs5_panel::{Report, BUTTON_GO, BUTTON_LEFT, BUTTON_RIGHT, COUNTS_PER_STEP, POINTER_MAX};
use log::{info, warn};
use render::xrender::XRenderer;
use render::{Renderer, Scene, SCREEN_HEIGHT, SCREEN_WIDTH};
use serde_json::json;
use tokio::sync::mpsc;
use x11rb::connection::Connection;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask, Keycode};
use x11rb::protocol::Event as XEvent;
use x11rb::rust_connection::RustConnection;

use crate::core::{Core, Event};
use crate::link::{self, Link};
use crate::Pc2Device;

/// Images uploaded ahead per frame: about 1.5 ms each on the BM5.
const PRELOADS: usize = 2;

pub const KEYS: &str = "\
neomaster --sim keys (after BeoSound5.exe's own keyboard emulation of the panel):

  Up / Down, mouse wheel   menu wheel, one list row per press
  A / Z                    pointer arc +1 / -1 (hold to sweep); PgUp / PgDn: +6 / -6
  1 .. 8                   jump the pointer to a zone: now playing, queue, favourites, titles,
                           albums, artists, covers, mode
  Left / Right             LEFT (drill in) / RIGHT (back)
  G or Return              GO; hold for the context menu
  + / -                    volume wheel
  S                        standby (this room); Shift+S: long standby (everything off)
  Esc or Q                 quit
";

pub fn run(
    startup: crate::Startup,
    device: Pc2Device,
    real_panel: bool,
    wheel_lab: bool,
    debug_cfg: &crate::debug::Config,
) -> Result<(), Box<dyn std::error::Error>> {
    let role = startup.role();
    let mut renderer = XRenderer::open_window("neomaster --sim", SCREEN_WIDTH, SCREEN_HEIGHT)?;
    // The stock look, where $NEOMASTER_STOCK_ASSETS points at the BM5's disk (see ui::assets).
    let assets = ui::Assets::from_env();
    renderer.set_font(assets.font())?;
    let conn = renderer.connection();
    let window = renderer.window();
    let wm_delete = renderer.wm_delete_window;
    info!("Simulator window open. Keys:\n{KEYS}");

    // Held keys repeat as presses without releases, so GO can be held for the context menu.
    if conn.xkb_use_extension(1, 0)?.reply()?.supported {
        let flag = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
        let _ =
            conn.xkb_per_client_flags(xkb::ID::USE_CORE_KBD.into(), flag, flag, 0u32.into(), 0u32.into(), 0u32.into())?.reply();
    } else {
        warn!("No XKB: holding GO will autorepeat instead of opening the context menu");
    }

    let (scene_tx, scene_rx) = render::mailbox::channel::<(Instant, Scene)>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<Event>();
    let invalidate = renderer.invalidator();

    // One frame in flight: draw the newest scene, wait until the X server has drawn it, repeat.
    // The BM5's server needs 30-50 ms for a full frame and the panel reports every 8 ms, so
    // without the wait frames pile up in the server and the screen trails the pointer by
    // seconds.
    //
    // Presents are also spaced at least one panel refresh apart (render::pacing): while waiting,
    // newer scenes replace the one in hand.
    // Page flipping (NEOMASTER_FLIP, on unless 0): frames go to the server with PresentPixmap
    // and are shown at vertical blank, scanned out directly where the driver can flip.
    // PresentCompleteNotify arrives on the input thread's event loop and comes back here.
    let (complete_tx, complete_rx) = std_mpsc::channel::<Shown>();
    let flip = std::env::var_os("NEOMASTER_FLIP").is_none_or(|v| v != "0")
        && match renderer.enable_flip() {
            Ok(on) => on,
            Err(e) => {
                warn!("Present: {e}; copying frames instead");
                false
            }
        };
    info!("frames are {}", if flip { "page-flipped with Present (vsync)" } else { "copied to the window" });
    let render_thread = std::thread::Builder::new().name("render".into()).spawn(move || {
        // NEOMASTER_BLEND=1: when a newer scene arrives while waiting for the refresh, show the
        // average of the two instead of only the newer one (smoother motion), merged item by
        // item into one scene (render::blend). NEOMASTER_BLEND=exact renders both scenes and
        // averages the pixels (twice the drawing).
        let blend_env = std::env::var("NEOMASTER_BLEND").unwrap_or_default();
        let blend = blend_env == "1" || blend_env == "exact";
        let exact = blend_env == "exact";
        // Flipping is paced by the display; then the pacer only spaces the two samples of a
        // blended frame.
        // Flipped frames start as late as they can before the vblank that shows them
        // (render::pacing::Deadline; NEOMASTER_DEADLINE=0 starts them as soon as the previous
        // frame is on screen). A blended frame's first sample is then taken half a refresh
        // before its second (NEOMASTER_BLEND_GAP_MS).
        let late = flip && std::env::var_os("NEOMASTER_DEADLINE").is_none_or(|v| v != "0");
        let mut deadline = render::pacing::Deadline::new();
        let preload = std::env::var_os("NEOMASTER_PRELOAD").is_none_or(|v| v != "0");
        let gap_ms = std::env::var("NEOMASTER_BLEND_GAP_MS").ok().and_then(|v| v.parse::<f64>().ok());
        let late_gap = gap_ms.map(|g| Duration::from_secs_f64(g / 1000.0)).unwrap_or(render::pacing::PANEL_REFRESH / 2);
        let mut pacer = if !flip {
            render::pacing::Pacer::from_env()
        } else if blend {
            // The second sample has to leave time to draw and flip before the next vblank.
            render::pacing::Pacer::new(Duration::from_secs_f64(gap_ms.unwrap_or(4.0) / 1000.0))
        } else {
            render::pacing::Pacer::new(Duration::ZERO)
        };
        while let Some(((mut made, mut scene), mut replaced)) = scene_rx.recv() {
            let mut earlier = None;
            let planned = if late { deadline.plan(Instant::now()) } else { None };
            if let Some(start) = planned {
                if blend {
                    // The first sample: the newest scene half a refresh before the second.
                    sleep_until(start.checked_sub(late_gap).unwrap_or(start));
                    if let Some(((m, s), r)) = scene_rx.try_recv() {
                        (made, scene, replaced) = (m, s, replaced + r + 1);
                    }
                }
                sleep_until(start);
                if let Some(((m, s), r)) = scene_rx.try_recv() {
                    earlier = Some(std::mem::replace(&mut scene, s));
                    (made, replaced) = (m, replaced + r + 1);
                }
            } else if let Some(due) = pacer.due(Instant::now()).filter(|_| !late) {
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                if let Some(((m, s), r)) = scene_rx.try_recv() {
                    earlier = Some(std::mem::replace(&mut scene, s));
                    (made, replaced) = (m, replaced + r + 1);
                }
            }
            let start = Instant::now();
            if !flip {
                pacer.presented(start);
            }
            let mut earlier = earlier.filter(|_| blend);
            let blended = earlier.is_some();
            if !exact {
                if let Some(e) = earlier.take() {
                    scene = render::blend::blend(&e, &scene);
                }
            }
            let drawn = if flip {
                renderer.flip_frame(earlier.as_ref(), &scene).map(Some)
            } else {
                match &earlier {
                    Some(e) => renderer.render_blend(e, &scene),
                    None => renderer.render(&scene),
                }
                .and_then(|()| renderer.sync())
                .map(|()| None)
            };
            let serial = match drawn {
                Ok(s) => s,
                Err(e) => {
                    log::error!("render: {e}");
                    return;
                }
            };
            let submitted = Instant::now();
            // How long the server took to draw the frame and program the flip: what a planned
            // frame needs before its vblank.
            let mut xdone = None;
            if late && serial.is_some() {
                if let Err(e) = renderer.sync() {
                    log::error!("render: {e}");
                    return;
                }
                let t = Instant::now();
                deadline.drawn(t - start);
                xdone = Some(t);
            }
            let uploads = renderer.take_uploads();
            // The frame is done and the vblank is not here yet: time to upload an image a later
            // frame will need (NEOMASTER_PRELOAD=0 leaves it to that frame).
            for _ in 0..if preload && serial.is_some() { PRELOADS } else { 0 } {
                match renderer.preload(&scene.upcoming) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        log::error!("render: {e}");
                        return;
                    }
                }
            }
            let ahead = renderer.take_uploads();
            // The other flip buffer is on screen until this frame is: wait for the flip.
            let mut missed = None;
            if let Some(serial) = serial {
                while let Ok(done) = complete_rx.recv_timeout(Duration::from_millis(100)) {
                    if done.serial.wrapping_sub(serial) as i32 >= 0 {
                        if let Some(at) = done.at {
                            missed = deadline.shown(done.msc, at);
                        }
                        break;
                    }
                }
            }
            let done = Instant::now();
            // When flipping, a blended frame's two samples are taken half a refresh apart after
            // the previous frame went on screen.
            if flip {
                pacer.presented(done);
            }
            crate::debug::Tap::global().emit("frame", || {
                let mut v = json!({
                    "wait_us": (start - made).as_micros() as u64,
                    "draw_us": (submitted - start).as_micros() as u64,
                    "shown_us": (done - start).as_micros() as u64,
                    "replaced": replaced,
                    "blended": blended,
                    "damaged_px": renderer.take_damaged(),
                });
                v["uploads"] = json!([uploads.images, uploads.convert_us, uploads.send_us]);
                v["preloads"] = json!([ahead.images, ahead.convert_us, ahead.send_us]);
                if late {
                    v["planned"] = json!(planned.is_some());
                    v["budget_us"] = json!(deadline.budget().as_micros() as u64);
                    if let Some(t) = xdone {
                        v["xdone_us"] = json!((t - start).as_micros() as u64);
                    }
                    if let Some(m) = missed {
                        v["missed"] = json!(m);
                    }
                }
                if let Some(p) = renderer.profile() {
                    v["profile"] = json!(p);
                }
                v
            });
        }
    })?;

    // Start on ARTISTS. The first report tells the decoder where the pointer is.
    let zones = ui::n_music_zones();
    let start = zones.iter().position(|z| z.name == "ARTISTS").map(|i| ui::zone_pointer(&zones, i)).unwrap_or(64);
    let panel = SimPanel { pointer: start, buttons: 0 };
    event_tx.send(panel.report(0, 0))?;

    let input_conn = conn.clone();
    let input_tx = event_tx.clone();
    std::thread::Builder::new().name("x11-input".into()).spawn(move || {
        if let Err(e) = input_loop(&input_conn, window, wm_delete, &input_tx, panel, &invalidate, &complete_tx) {
            log::error!("x11 input: {e}");
        }
        let _ = input_tx.send(Event::Quit);
    })?;

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    // N.MUSIC: Music Assistant if configured (the library arrives from the mirror), else a
    // made-up library
    // The wheel lab browses the made-up library and plays nothing.
    let (music, ma_queue) = if wheel_lab {
        info!("Wheel lab: LEFT / RIGHT cycle the menu wheel's motion models; made-up library, no music, no AirPlay");
        (None, tokio::sync::watch::channel(None).1)
    } else {
        crate::music::spawn(&rt, true, &startup.settings.music_assistant, event_tx.clone())
    };
    let lib = if music.is_some() { ui::Library::empty() } else { ui::fake::Library::generate() };
    let ui = ui::Ui::with_assets(lib, assets);
    // the lab needs a list to turn: start browsing N.MUSIC, not in the after-boot MODE list
    let ui = if wheel_lab { ui.wheel_lab().browsing() } else { ui };
    crate::debug::server::start(&rt, debug_cfg, event_tx.clone(), crate::debug_hello("sim", role, device))?;
    let aux_out = a_aux::loopback::Loopback::new(crate::settings_rt::loopback_config(&startup.settings.aux));
    info!("Masterlink role {role:?}, {device:?} PC2");
    let pc2 = crate::spawn_pc2(&rt, device, role, event_tx.clone());
    let link = Link::new(link::Config::from_settings(&startup.settings));
    let (tuner, radio_tx) = crate::radio_actor::spawn(&rt, &startup.settings.music_assistant, ma_queue, event_tx.clone());
    let airplay: Box<dyn crate::core::AirPlayOut> = match wheel_lab {
        true => Box::new(crate::core::NoAirPlay),
        false => match crate::core::start_airplay(event_tx.clone(), &startup.settings.aux.playback) {
            Some(r) => Box::new(r),
            None => Box::new(crate::core::NoAirPlay),
        },
    };
    let panel = if real_panel {
        crate::panel_actor::Panel::Usb(crate::panel_actor::spawn(event_tx.clone())?)
    } else {
        crate::panel_actor::Panel::None
    };
    let core =
        startup.attach(&rt, Core::new(ui, panel, aux_out, link, pc2, scene_tx), event_tx.clone()).with_radio(tuner, radio_tx);
    let core = match music {
        Some(m) => core.with_music(m),
        None => core,
    };
    rt.block_on(core.with_airplay(airplay).run(event_rx));
    drop(rt);
    let _ = render_thread.join();
    Ok(())
}

// X keysyms used below
const XK_RETURN: u32 = 0xff0d;
const XK_ESCAPE: u32 = 0xff1b;
const XK_LEFT: u32 = 0xff51;
const XK_UP: u32 = 0xff52;
const XK_RIGHT: u32 = 0xff53;
const XK_DOWN: u32 = 0xff54;
const XK_PAGE_UP: u32 = 0xff55;
const XK_PAGE_DOWN: u32 = 0xff56;
const XK_KP_ADD: u32 = 0xffab;
const XK_KP_SUBTRACT: u32 = 0xffad;

struct Keymap {
    min: u8,
    per: usize,
    syms: Vec<u32>,
}

impl Keymap {
    fn load(conn: &RustConnection) -> Result<Keymap, Box<dyn std::error::Error>> {
        let setup = conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let r = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        Ok(Keymap { min, per: r.keysyms_per_keycode as usize, syms: r.keysyms })
    }

    /// The unshifted keysym, letters lower-cased.
    fn keysym(&self, code: Keycode) -> u32 {
        let i = (code.saturating_sub(self.min)) as usize * self.per;
        let s = self.syms.get(i).copied().unwrap_or(0);
        if (b'A' as u32..=b'Z' as u32).contains(&s) {
            s + 32
        } else {
            s
        }
    }
}

/// The simulated panel: what a real report would carry.
struct SimPanel {
    pointer: u8,
    buttons: u8,
}

impl SimPanel {
    fn report(&self, menu: i32, volume: i32) -> Event {
        Event::PanelReport(
            Report {
                menu: menu.clamp(-127, 127) as i8,
                volume: volume.clamp(-127, 127) as i8,
                pointer: self.pointer,
                buttons: self.buttons,
            }
            .encode(),
        )
    }
}

fn button_for(sym: u32) -> Option<u8> {
    match sym {
        XK_LEFT => Some(BUTTON_LEFT),
        XK_RIGHT => Some(BUTTON_RIGHT),
        XK_RETURN => Some(BUTTON_GO),
        s if s == b'g' as u32 => Some(BUTTON_GO),
        _ => None,
    }
}

fn input_loop(
    conn: &Arc<RustConnection>,
    window: u32,
    wm_delete: u32,
    tx: &mpsc::UnboundedSender<Event>,
    mut panel: SimPanel,
    invalidate: &AtomicBool,
    complete: &std_mpsc::Sender<Shown>,
) -> Result<(), Box<dyn std::error::Error>> {
    let keymap = Keymap::load(conn)?;
    let zones = ui::n_music_zones();
    let send = |e: Event| tx.send(e).map_err(|_| "core stopped");
    loop {
        match conn.wait_for_event()? {
            XEvent::KeyPress(k) if k.event == window => {
                let sym = keymap.keysym(k.detail);
                if let Some(b) = button_for(sym) {
                    if panel.buttons & b == 0 {
                        panel.buttons |= b;
                        send(panel.report(0, 0))?;
                    }
                    continue;
                }
                let ch = char::from_u32(sym).unwrap_or('\0');
                match (sym, ch) {
                    (XK_ESCAPE, _) | (_, 'q') => return Ok(()),
                    (XK_UP, _) => send(panel.report(-COUNTS_PER_STEP, 0))?,
                    (XK_DOWN, _) => send(panel.report(COUNTS_PER_STEP, 0))?,
                    (_, 'a') | (XK_PAGE_UP, _) | (_, 'z') | (XK_PAGE_DOWN, _) => {
                        let d: i32 = match ch {
                            'a' => 1,
                            'z' => -1,
                            _ if sym == XK_PAGE_UP => 6,
                            _ => -6,
                        };
                        panel.pointer = (panel.pointer as i32 + d).clamp(0, POINTER_MAX as i32) as u8;
                        send(panel.report(0, 0))?;
                    }
                    (_, '1'..='8') => {
                        // zone order on the arc, skipping the second now-playing range
                        let i = ch as usize - '1' as usize;
                        if i < zones.len() {
                            panel.pointer = ui::zone_pointer(&zones, i);
                            send(panel.report(0, 0))?;
                        }
                    }
                    (XK_KP_ADD, _) | (_, '+') | (_, '=') => send(panel.report(0, 4))?, // 4 counts: one stock volume step
                    (XK_KP_SUBTRACT, _) | (_, '-') => send(panel.report(0, -4))?,
                    (_, 's') if u16::from(k.state) & u16::from(KeyButMask::SHIFT) != 0 => send(Event::AllStandby)?,
                    (_, 's') => send(Event::Standby)?,
                    _ => {}
                }
            }
            XEvent::KeyRelease(k) if k.event == window => {
                if let Some(b) = button_for(keymap.keysym(k.detail)) {
                    panel.buttons &= !b;
                    send(panel.report(0, 0))?;
                }
            }
            XEvent::ButtonPress(b) if b.event == window => match b.detail {
                4 => send(panel.report(-COUNTS_PER_STEP, 0))?,
                5 => send(panel.report(COUNTS_PER_STEP, 0))?,
                _ => {}
            },
            XEvent::Expose(_) => {
                // The renderer only redraws what changed; an exposed window needs all of it.
                invalidate.store(true, Ordering::Relaxed);
                send(Event::Redraw)?
            }
            XEvent::PresentCompleteNotify(c) => {
                if c.serial == 1 {
                    info!("first frame presented by {:?} (Flip means page flipping works)", c.mode);
                }
                let _ = complete.send(Shown { serial: c.serial, msc: c.msc, at: vblank_instant(c.ust) });
            }
            XEvent::ClientMessage(m) if m.data.as_data32()[0] == wm_delete => return Ok(()),
            XEvent::Error(e) => warn!("X11 error: {e:?}"),
            _ => {}
        }
    }
}

/// A PresentCompleteNotify: the request's serial, and the vblank (msc, and when) it went on
/// screen at.
struct Shown {
    serial: u32,
    msc: u64,
    at: Option<Instant>,
}

/// `ust` (microseconds of CLOCK_MONOTONIC, the X server's clock) as an Instant; `None` if the
/// server gave none.
fn vblank_instant(ust: u64) -> Option<Instant> {
    if ust == 0 {
        return None;
    }
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime only writes the timespec it is given.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
        return None;
    }
    let now_us = ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000;
    Instant::now().checked_sub(Duration::from_micros(now_us.checked_sub(ust)?))
}

fn sleep_until(t: Instant) {
    std::thread::sleep(t.saturating_duration_since(Instant::now()));
}
