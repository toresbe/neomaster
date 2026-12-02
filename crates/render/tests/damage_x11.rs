//! Drawing only the damage must leave the same pixels as drawing everything. Needs an X server,
//! so it is ignored by default; run it under Xvfb:
//!
//! ```sh
//! xvfb-run -s "-screen 0 1024x768x24" cargo test -p render --test damage_x11 -- --ignored --test-threads=1
//! ```

#![cfg(feature = "xrender")]

use render::xrender::XRenderer;
use render::{Align, Blend, Color, Image, ImageDraw, Rect, Renderer, Scene, SCREEN_HEIGHT, SCREEN_WIDTH};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat};

fn scene(step: u32, beam: &std::sync::Arc<Image>, tile: &std::sync::Arc<Image>) -> Scene {
    let mut s = Scene::new(Color::rgb(10, 10, 20));
    s.fill(Rect::new(0, 0, 1024, 40), Color::rgb(40, 40, 60));
    // A list that scrolls every fourth step, with a translucent highlight over it.
    let scroll = (step / 4) as i32 * 7;
    for i in 0..8 {
        s.text(40, 120 + i * 60 - scroll, 28, Color::rgb(200, 200, 200), Align::Left, format!("Row {i} of the list"));
    }
    s.fill(Rect::new(30, 150, 500, 50), Color::rgba(255, 255, 255, 60));
    // Labels on the right; the one nearest the beam is lit, and one comes and goes.
    for i in 0..7 {
        let lit = i == (step % 7) as i32;
        let c = if lit { Color::WHITE } else { Color::rgb(128, 128, 128) };
        s.text(900, 120 + i * 80, 24, c, Align::Right, format!("LABEL {i}"));
    }
    if step % 3 == 0 {
        s.text(512, 700, 32, Color::rgb(255, 200, 0), Align::Center, "now and then");
    }
    // The beam turns and changes tint; a tile moves beneath it.
    let angle = -0.6 + step as f32 * 0.09;
    s.image(tile, Rect::new(600 + (step as i32 * 13) % 300, 300, 120, 120), 0.8);
    s.draw(ImageDraw {
        image: beam.clone(),
        src: beam.rect(),
        dst: Rect::new(450, 334, 601, 101),
        opacity: 0.9,
        blend: Blend::Add,
        tint: Some(Color::rgb(0, (200 - step * 5).min(255) as u8, 255)),
        angle,
    });
    s
}

fn grab(r: &XRenderer) -> Vec<u8> {
    let conn = r.connection();
    conn.get_image(ImageFormat::Z_PIXMAP, r.window(), 0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, !0).unwrap().reply().unwrap().data
}

#[test]
#[ignore = "needs an X server (run under xvfb-run)"]
fn damage_redraw_matches_full_redraw() {
    let mut r = XRenderer::open_window("damage test", SCREEN_WIDTH, SCREEN_HEIGHT).unwrap();
    let beam = Image::from_fn(601, 101, |x, y| {
        let a = ((1.0 - (y - 0.5).abs() * 2.0) * (1.0 - x)).clamp(0.0, 1.0);
        [255, 255, 255, (a * 255.0) as u8]
    });
    let tile = Image::from_fn(64, 64, |x, y| [(x * 255.0) as u8, (y * 255.0) as u8, 128, 255]);
    let mut partial_frames = 0;
    for step in 0..30 {
        let s = scene(step, &beam, &tile);
        r.take_damaged();
        r.render(&s).unwrap();
        r.sync().unwrap();
        let damaged = r.take_damaged();
        if step == 0 {
            continue;
        }
        if damaged < SCREEN_WIDTH as u64 * SCREEN_HEIGHT as u64 {
            partial_frames += 1;
        }
        let partial = grab(&r);
        r.invalidator().store(true, std::sync::atomic::Ordering::Relaxed);
        r.render(&s).unwrap();
        r.sync().unwrap();
        let full = grab(&r);
        let differ = partial.chunks(4).zip(full.chunks(4)).filter(|(a, b)| a[..3] != b[..3]).count();
        assert_eq!(differ, 0, "step {step}: {differ} pixels differ from a full redraw (last damage {} px)", damaged);
    }
    assert!(partial_frames > 20, "only {partial_frames} frames were partial");
}

fn images() -> (std::sync::Arc<Image>, std::sync::Arc<Image>) {
    let beam = Image::from_fn(601, 101, |x, y| {
        let a = ((1.0 - (y - 0.5).abs() * 2.0) * (1.0 - x)).clamp(0.0, 1.0);
        [255, 255, 255, (a * 255.0) as u8]
    });
    let tile = Image::from_fn(64, 64, |x, y| [(x * 255.0) as u8, (y * 255.0) as u8, 128, 255]);
    (beam, tile)
}

#[test]
#[ignore = "needs an X server (run under xvfb-run)"]
fn blend_is_the_average_and_the_next_frame_clears_it() {
    let mut r = XRenderer::open_window("blend test", SCREEN_WIDTH, SCREEN_HEIGHT).unwrap();
    let (beam, tile) = images();
    let full = |r: &mut XRenderer, s: &Scene| {
        r.invalidator().store(true, std::sync::atomic::Ordering::Relaxed);
        r.render(s).unwrap();
        r.sync().unwrap();
        grab(r)
    };
    for step in 1..12 {
        let (a, b) = (scene(2 * step - 1, &beam, &tile), scene(2 * step, &beam, &tile));
        r.render_blend(&a, &b).unwrap();
        r.sync().unwrap();
        let blended = grab(&r);
        let (ga, gb) = (full(&mut r, &a), full(&mut r, &b));
        let mut worst = 0;
        for i in (0..blended.len()).filter(|i| i % 4 != 3) {
            let want = (ga[i] as i32 * 128 + gb[i] as i32 * 127 + 127) / 255;
            worst = worst.max((blended[i] as i32 - want).abs());
        }
        assert!(worst <= 2, "step {step}: blend off by {worst} from the average of the two scenes");
        // A plain frame of the newer scene alone (nothing to redraw in the back buffer) still
        // takes the blend off the window.
        r.render_blend(&a, &b).unwrap();
        r.render(&b).unwrap();
        r.sync().unwrap();
        let unmixed = grab(&r);
        assert_eq!(unmixed, gb, "step {step}: the blend stayed on screen");
        // A plain frame after a blend shows only its own scene.
        r.render_blend(&a, &b).unwrap();
        let c = scene(2 * step + 1, &beam, &tile);
        r.render(&c).unwrap();
        r.sync().unwrap();
        let plain = grab(&r);
        assert_eq!(plain, full(&mut r, &c), "step {step}: blended pixels left behind");
    }
}

fn wait_complete(r: &XRenderer, serial: u32) {
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    let conn = r.connection();
    loop {
        if let Event::PresentCompleteNotify(c) = conn.wait_for_event().unwrap() {
            if c.serial == serial {
                return;
            }
        }
    }
}

#[test]
#[ignore = "needs an X server (run under xvfb-run)"]
fn flipped_frames_match_full_redraws() {
    let mut r = XRenderer::open_window("flip test", SCREEN_WIDTH, SCREEN_HEIGHT).unwrap();
    assert!(r.enable_flip().unwrap(), "no Present extension");
    let (beam, tile) = images();
    for step in 1..16 {
        let (a, b) = (scene(2 * step - 1, &beam, &tile), scene(2 * step, &beam, &tile));
        let blend = step % 3 == 0;
        let serial = r.flip_frame(blend.then_some(&a), &b).unwrap();
        wait_complete(&r, serial);
        let shown = grab(&r);
        // The reference: the copy path's full redraws of the same scenes.
        r.invalidator().store(true, std::sync::atomic::Ordering::Relaxed);
        r.render(&b).unwrap();
        r.sync().unwrap();
        let gb = grab(&r);
        let mut worst = 0;
        if blend {
            r.invalidator().store(true, std::sync::atomic::Ordering::Relaxed);
            r.render(&a).unwrap();
            r.sync().unwrap();
            let ga = grab(&r);
            for i in (0..shown.len()).filter(|i| i % 4 != 3) {
                let want = (ga[i] as i32 * 128 + gb[i] as i32 * 127 + 127) / 255;
                worst = worst.max((shown[i] as i32 - want).abs());
            }
        } else {
            for i in (0..shown.len()).filter(|i| i % 4 != 3) {
                worst = worst.max((shown[i] as i32 - gb[i] as i32).abs());
            }
        }
        assert!(worst <= 2, "step {step} (blend {blend}): flipped frame off by {worst}");
    }
}

#[test]
#[ignore = "needs an X server (run under xvfb-run)"]
fn merged_blend_is_close_to_the_exact_blend() {
    let mut r = XRenderer::open_window("merge test", SCREEN_WIDTH, SCREEN_HEIGHT).unwrap();
    let (beam, tile) = images();
    let full = |r: &mut XRenderer, s: &Scene| {
        r.invalidator().store(true, std::sync::atomic::Ordering::Relaxed);
        r.render(s).unwrap();
        r.sync().unwrap();
        grab(r)
    };
    let (mut total, mut off4, mut worst) = (0usize, 0usize, 0i32);
    for step in 1..12 {
        let (a, b) = (scene(2 * step - 1, &beam, &tile), scene(2 * step, &beam, &tile));
        let merged = full(&mut r, &render::blend::blend(&a, &b));
        let (ga, gb) = (full(&mut r, &a), full(&mut r, &b));
        for i in (0..merged.len()).filter(|i| i % 4 != 3) {
            let want = (ga[i] as i32 + gb[i] as i32 + 1) / 2;
            let d = (merged[i] as i32 - want).abs();
            total += 1;
            if d > 4 {
                off4 += 1;
            }
            worst = worst.max(d);
        }
    }
    let share = off4 as f64 / total as f64;
    println!("merged blend: {:.3}% of channels more than 4 levels from the exact blend, worst {worst}", share * 100.0);
    // The test scenes jump much further between samples than the UI does (a tile moves 13 px, the
    // list 7 px at a time), and moved text is drawn twice at half strength (see render::blend).
    assert!(share < 0.02, "{:.3}% of channels more than 4 levels off", share * 100.0);
}
