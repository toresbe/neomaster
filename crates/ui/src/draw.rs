//! The layout, measured from the stock screen (1024x768) on 27 Nov 2026.
//!
//! Everything sits on circles about one centre, (1153, 384), just off the right edge:
//! - the menu arc and its pointer at radius 893, the zone labels at the stock label angles with
//!   their centres at radius 923, right-aligned 22 px left of the arc;
//! - list rows at radius 494 (the centre row at 499), one row per 10.4 degrees;
//! - covers at radius 379 (centres), one per 19.65 degrees, 108 px in the centre and 81 px out;
//! - the selected album's cover, artist and album in between, left edge on radius 839.
//!
//! Text is BeoFont (or the bundled stand-in) at 16 px, 18 px for the centre row and 30 px for
//! the now-playing title. Labels are grey 128, the current one the arc's colour, and the one at
//! the beam goes white as the beam reaches it (see [`crate::arc`]); rows are white; the
//! now-playing title is grey 140 and its caption grey 78.

use std::f32::consts::PI;
use std::sync::Arc;

use render::{Align, Blend, Color, Font, Image, ImageDraw, Rect, Scene};

use crate::{ContextKind, Item, Root, Time, Ui, ViewKind, FADE_BLACK, FADE_IN, FADE_OUT, LETTER_HOLD, VOLUME_FADE};

const CX: f32 = 1153.0;
const CY: f32 = 384.0;
const ARC_R: f32 = 893.0;
const ARC_X: i32 = 260;
const LABEL_GAP: f32 = 22.0;
/// The labels' text centres are this far out along their angle (all seven N.MUSIC labels on the
/// stock screen sit on it to the pixel).
const LABEL_R: f32 = 923.0;
/// The flare is drawn 96 px square (stock `SelectorBeamControl`, from the 177 px texture).
const FLARE_SIZE: f32 = 96.0;

const LIST_R: f32 = 494.0;
const LIST_R_CENTRE: f32 = 499.0;
const LIST_STEP: f32 = 10.4;
const LIST_MAX_W: f32 = 195.0;
const LIST_MAX_W_CENTRE: f32 = 230.0;

const COVER_R: f32 = 379.0;
const COVER_STEP: f32 = 19.65;
const COVER_SMALL: f32 = 81.0;
/// Covers made and uploaded ahead on each side of the cursor.
const COVERS_AHEAD: usize = 6;
/// Covers made ahead per frame.
const COVERS_MADE: usize = 2;
const COVER_BIG: f32 = 108.0;

const SMALL: f32 = 16.0;
const CENTRE: f32 = 18.0;
const NP_SIZE: u16 = 30;

const WHITE: Color = Color::rgb(255, 255, 255);
const LABEL_GREY: Color = Color::rgb(128, 128, 128);
const ITEM_GREY: Color = Color::rgb(153, 153, 153);
const NP_GREY: Color = Color::rgb(140, 140, 140);
const CAPTION_GREY: Color = Color::rgb(78, 78, 78);
const MARKER: Color = Color::rgb(0, 64, 255);

fn polar(r: f32, deg: f32) -> (f32, f32) {
    let a = deg.to_radians();
    (CX - r * a.cos(), CY + r * a.sin())
}

fn arc_x(y: f32) -> f32 {
    let dy = (y - CY).clamp(-ARC_R + 1.0, ARC_R - 1.0);
    CX - (ARC_R * ARC_R - dy * dy).sqrt()
}

/// `text` cut to `max` px at `size`, ending in an ellipsis if it was cut.
pub(crate) fn fit(font: &mut Font, text: &str, size: u16, max: f32) -> String {
    if font.width(text, size) as f32 <= max {
        return text.to_string();
    }
    let dots = if font.has_glyph('…') { "…" } else { "..." };
    let mut t: Vec<char> = text.chars().collect();
    while !t.is_empty() {
        t.pop();
        let s: String = t.iter().collect::<String>().trim_end().to_string() + dots;
        if font.width(&s, size) as f32 <= max {
            return s;
        }
    }
    dots.to_string()
}

/// Greedy word wrap into at most `lines` lines of `max` px; the last one ends in an ellipsis if
/// text is left over.
fn wrap(font: &mut Font, text: &str, size: u16, max: f32, lines: usize) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() && out.len() < lines {
        let mut line = words[i].to_string();
        i += 1;
        while i < words.len() {
            let candidate = format!("{line} {}", words[i]);
            if font.width(&candidate, size) as f32 > max {
                break;
            }
            line = candidate;
            i += 1;
        }
        out.push(line);
    }
    if i < words.len() {
        if let Some(last) = out.last_mut() {
            let rest = format!("{last} {}", words[i..].join(" "));
            *last = fit(font, &rest, size, max);
        }
    }
    for l in &mut out {
        if font.width(l, size) as f32 > max {
            *l = fit(font, l, size, max);
        }
    }
    out
}

fn rect_centred(cx: f32, cy: f32, size: f32) -> Rect {
    let s = size.round();
    Rect::new((cx - s / 2.0).round() as i32, (cy - s / 2.0).round() as i32, s as u32, s as u32)
}

/// What the frame shows while views change.
struct Phase {
    /// Whose content, if anyone's, and how opaque.
    content: Option<(usize, f32)>,
    /// The arc, its labels and the now-playing thumbnail.
    chrome: f32,
    /// Covers are still "loading": draw default covers.
    placeholders: bool,
}

impl Ui {
    fn phase(&self, now: Time) -> Phase {
        let current = self.zone_index();
        let np = |z: usize| self.zones[z].kind == ViewKind::NowPlaying;
        let Some(sw) = self.switch else {
            return Phase { content: Some((current, 1.0)), chrome: if np(current) { 0.0 } else { 1.0 }, placeholders: false };
        };
        let e = now.saturating_sub(sw.start);
        let from_np = sw.from.is_some_and(np);
        let to_np = np(current);
        let steady_chrome = !from_np && !to_np;
        if e < FADE_OUT {
            let o = 1.0 - e.as_secs_f32() / FADE_OUT.as_secs_f32();
            let chrome = if steady_chrome {
                1.0
            } else if from_np {
                0.0
            } else {
                o
            };
            Phase { content: sw.from.map(|z| (z, o)), chrome, placeholders: false }
        } else if e < FADE_OUT + FADE_BLACK {
            Phase { content: None, chrome: if steady_chrome { 1.0 } else { 0.0 }, placeholders: false }
        } else {
            let o = ((e - FADE_OUT - FADE_BLACK).as_secs_f32() / FADE_IN.as_secs_f32()).min(1.0);
            let chrome = if steady_chrome {
                1.0
            } else if to_np {
                0.0
            } else {
                o
            };
            Phase { content: Some((current, o)), chrome, placeholders: o < 1.0 }
        }
    }

    pub(crate) fn paint(&mut self, s: &mut Scene, now: Time) {
        let phase = self.phase(now);
        if phase.chrome > 0.0 {
            self.paint_arc(s, phase.chrome);
            if self.in_settings() {
                crate::settings_menu::paint_icon(s, phase.chrome);
            } else {
                let art = self.playing_art_small();
                s.image(&art, Rect::new(20, 343, 82, 82), phase.chrome);
            }
        }
        if let Some((z, o)) = phase.content {
            if let Root::Settings(id) = self.zones[z].root {
                self.paint_settings(s, id, o);
                self.paint_volume(s, now);
                return;
            }
            match self.zones[z].kind {
                ViewKind::NowPlaying => self.paint_now_playing(s, o),
                ViewKind::List | ViewKind::Menu => self.paint_list(s, z, o, now),
                ViewKind::Covers => self.paint_covers(s, z, o, phase.placeholders),
                ViewKind::Info => {}
            }
        }
        self.paint_volume(s, now);
    }

    /// The label angle of every zone that has a label, by zone index: degrees in this file's
    /// convention (positive is down), from the stock table for that many labels.
    fn label_angles(&self) -> Vec<(usize, f32)> {
        let labelled = self.labelled_zones();
        let angles = crate::arc::label_angles(labelled.len());
        // zones run bottom first, the table top first
        labelled.iter().zip(angles.iter().rev()).map(|(z, a)| (*z, -a.to_degrees())).collect()
    }

    fn paint_arc(&mut self, s: &mut Scene, opacity: f32) {
        let arc = self.assets.arc.clone();
        s.draw(ImageDraw {
            src: arc.rect(),
            dst: Rect::new(ARC_X, 0, arc.width, arc.height),
            image: arc,
            opacity,
            blend: Blend::Add,
            tint: None,
            angle: 0.0,
        });
        let labels = self.label_angles();
        // the pointer's label, also while no source is picked and the view stays MODE
        let current = self.pointer_zone();
        // the label the beam picks lights up as the beam nears it
        let top_first = crate::arc::label_angles(labels.len());
        let lit = labels.len().saturating_sub(1).saturating_sub(crate::arc::label_index(self.beam, top_first));
        for (i, (z, a)) in labels.iter().enumerate() {
            let y = CY + LABEL_R * a.to_radians().sin();
            let up = -a.to_radians();
            let base = if *z == current { crate::arc::colour_at(up) } else { LABEL_GREY };
            let light = if i == lit { crate::arc::label_light(up - self.beam) } else { 0.0 };
            let colour = crate::arc::mix(base, WHITE, light);
            s.text(
                (arc_x(y) - LABEL_GAP).round() as i32,
                (y + 6.0).round() as i32,
                SMALL as u16,
                colour.with_opacity(opacity),
                Align::Right,
                self.zones[*z].name,
            );
        }
        // the pointer: a beam along the radius, tinted with the arc's colour where it is, and a
        // white flare on the arc
        let a = -self.beam.to_degrees();
        let (px, py) = polar(ARC_R, a);
        let beam = self.assets.beam.clone();
        let angle = (py - CY).atan2(px - CX) + PI;
        s.draw(ImageDraw {
            src: beam.rect(),
            dst: Rect::new(
                (px - beam.width as f32 / 2.0).round() as i32,
                (py - beam.height as f32 / 2.0).round() as i32,
                beam.width,
                beam.height,
            ),
            image: beam,
            opacity: opacity * self.beam_glow.value,
            blend: Blend::Add,
            tint: Some(crate::arc::colour_at(self.beam)),
            angle,
        });
        let flare = self.assets.flare.clone();
        s.draw(ImageDraw {
            src: flare.rect(),
            dst: rect_centred(px, py, FLARE_SIZE),
            image: flare,
            opacity,
            blend: Blend::Add,
            tint: None,
            angle: 0.0,
        });
    }

    fn playing_art_small(&mut self) -> Arc<Image> {
        match self.now.as_ref().map(|n| n.cover) {
            Some(c) if c != crate::Cover::default() => self.art(c),
            _ => self.assets.cover_small.clone(),
        }
    }

    /// The cover, artist and album shown for a selected item.
    fn selection_of(&self, item: Item) -> Option<(crate::Cover, String, String)> {
        let lib = &self.lib;
        let album = |a: usize| (lib.albums[a].cover, lib.albums[a].artist.clone(), lib.albums[a].title.clone());
        match item {
            Item::Album(a) => Some(album(a)),
            Item::Track(t) => match lib.tracks[t].album {
                Some(a) => Some(album(a)),
                None => Some((lib.tracks[t].cover, lib.tracks[t].artist.clone(), lib.tracks[t].title.clone())),
            },
            Item::Queued(q) => self.queue.get(q).map(|e| (e.cover, e.artist.clone(), e.title.clone())),
            _ => None,
        }
    }

    pub(crate) fn is_playing(&self, item: Item) -> bool {
        if let Item::Queued(q) = item {
            return self.queue_current == Some(q);
        }
        let Some(np) = self.now.as_ref() else { return false };
        match item {
            Item::Track(t) => np.uri.as_deref() == Some(self.lib.tracks[t].uri.as_str()),
            Item::Album(a) => np.album_uri.as_deref() == Some(self.lib.albums[a].uri.as_str()),
            Item::Queued(q) => self.queue_current == Some(q),
            _ => false,
        }
    }

    /// The selected album's cover, artist and album, between the arc and the list.
    fn paint_selection(&mut self, s: &mut Scene, item: Item, opacity: f32, placeholder: bool) {
        let Some((cover, artist, title)) = self.selection_of(item) else { return };
        let art = if placeholder { self.assets.cover_medium.clone() } else { self.art(cover) };
        s.image(&art, Rect::new(314, 330, COVER_BIG as u32, COVER_BIG as u32), opacity);
        let artist = fit(&mut self.font, &artist, SMALL as u16, 260.0);
        let title = fit(&mut self.font, &title, SMALL as u16, 260.0);
        s.text(323, 483, SMALL as u16, WHITE.with_opacity(opacity), Align::Left, artist);
        s.text(333, 557, SMALL as u16, WHITE.with_opacity(opacity), Align::Left, title);
    }

    /// One row on the list curve. `d` is its distance from the centre row, in rows.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_row(
        &mut self,
        s: &mut Scene,
        d: f32,
        text: &str,
        colour: Color,
        centre_colour: Color,
        opacity: f32,
        marker: bool,
    ) {
        let t = (1.0 - d.abs()).max(0.0);
        let (x, y) = polar(LIST_R + (LIST_R_CENTRE - LIST_R) * t, d * LIST_STEP);
        if !(-20.0..=788.0).contains(&y) {
            return;
        }
        let size = (SMALL + (CENTRE - SMALL) * t).round() as u16;
        let text = fit(&mut self.font, text, size, LIST_MAX_W + (LIST_MAX_W_CENTRE - LIST_MAX_W) * t);
        let colour = if t > 0.5 { centre_colour } else { colour };
        s.text(x.round() as i32, (y + 5.0).round() as i32, size, colour.with_opacity(opacity), Align::Left, text);
        if marker {
            s.fill(Rect::new(x.round() as i32 - 13, (y - 24.0).round() as i32, 2, 49), MARKER.with_opacity(opacity));
        }
    }

    fn paint_context(&mut self, s: &mut Scene, opacity: f32) {
        let scroll = self.context_scroll;
        if matches!(self.context_kind, ContextKind::AddTo(_)) {
            s.text(333, (CY + 5.0) as i32, SMALL as u16, ITEM_GREY.with_opacity(opacity), Align::Left, "ADD TO");
        }
        for (i, e) in self.context_entries().iter().enumerate() {
            let colour = match e.as_str() {
                "RED" => Color::rgb(255, 0, 0),
                "GREEN" => Color::rgb(0, 255, 0),
                "YELLOW" => Color::rgb(255, 255, 0),
                "BLUE" => Color::rgb(0, 0, 255),
                "ADD TO  QUEUE" => WHITE,
                _ => ITEM_GREY,
            };
            self.paint_row(s, i as f32 - scroll, e, colour, if colour == ITEM_GREY { WHITE } else { colour }, opacity, false);
        }
    }

    /// Name the covers of the entries next to the cursor as upcoming, those in the direction the
    /// list is moving first. At most [`COVERS_MADE`] that are not made yet are made per frame.
    fn upcoming_covers(&mut self, s: &mut Scene, z: usize) {
        let Some(level) = self.level_of(z) else { return };
        let cursor = level.cursor;
        // the list trails the cursor
        let lag = cursor as f32 - level.scroll;
        let up = (1..=COVERS_AHEAD).map(|d| cursor.checked_add(d));
        let down = (1..=COVERS_AHEAD).map(|d| cursor.checked_sub(d));
        let near: Vec<Option<usize>> = if lag > 0.05 {
            up.chain(down).collect()
        } else if lag < -0.05 {
            down.chain(up).collect()
        } else {
            up.zip(down).flat_map(|(a, b)| [a, b]).collect()
        };
        let items: Vec<Item> = near.into_iter().flatten().filter_map(|i| level.items.get(i).copied()).collect();
        let mut made = 0;
        for item in items {
            let cover = match item {
                Item::Album(a) => Some(self.lib.albums[a].cover),
                _ => self.selection_of(item).map(|sel| sel.0),
            };
            let Some(cover) = cover else { continue };
            if !self.has_art(cover) {
                if made == COVERS_MADE {
                    continue;
                }
                made += 1;
            }
            s.upcoming.push(self.art(cover));
        }
    }

    fn paint_list(&mut self, s: &mut Scene, z: usize, opacity: f32, now: Time) {
        let Some(level) = self.level_of(z) else { return };
        let (scroll, cursor, alphabetical) = (level.scroll, level.cursor, level.alphabetical);
        let current = level.items.get(cursor).copied();
        // only the rows on screen: N.RADIO's NAMES has ~58,000
        let lo = (scroll - 5.0).ceil().max(0.0) as usize;
        let hi = ((scroll + 5.0).floor().max(-1.0) + 1.0) as usize;
        let rows: Vec<(usize, Item)> = level
            .items
            .iter()
            .enumerate()
            .skip(lo)
            .take(hi.saturating_sub(lo))
            .filter(|(i, _)| (*i as f32 - scroll).abs() < 5.0)
            .map(|(i, it)| (i, *it))
            .collect();
        if let Some(item) = current {
            self.paint_selection(s, item, opacity, false);
            self.upcoming_covers(s, z);
        }
        if self.context.is_some() && z == self.zone_index() {
            self.paint_context(s, opacity);
            return;
        }
        if rows.is_empty() {
            return;
        }
        for (i, item) in rows {
            let label = match self.level_of(z) {
                Some(l) => self.row_label(l, item),
                None => self.label(item),
            };
            let colour = WHITE;
            let marker = self.is_playing(item);
            self.paint_row(s, i as f32 - scroll, &label, colour, colour, opacity, marker);
        }
        // the first letter while the wheel turns through a sorted list
        if alphabetical && now < self.last_step + LETTER_HOLD && z == self.zone_index() {
            if let Some(item) = current {
                let first: String = self.label(item).chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                s.text(610, (CY + 5.0) as i32, SMALL as u16, WHITE.with_opacity(opacity), Align::Left, first);
            }
        }
    }

    fn paint_covers(&mut self, s: &mut Scene, z: usize, opacity: f32, placeholders: bool) {
        let Some(level) = self.level_of(z) else { return };
        let scroll = level.scroll;
        let current = level.items.get(level.cursor).copied();
        let covers: Vec<(f32, Item)> =
            level.items.iter().enumerate().map(|(i, it)| (i as f32 - scroll, *it)).filter(|(d, _)| d.abs() < 4.0).collect();
        if let Some(item) = current {
            self.paint_selection(s, item, opacity, placeholders);
            if !placeholders {
                self.upcoming_covers(s, z);
            }
        }
        if self.context.is_some() && z == self.zone_index() {
            self.paint_context(s, opacity);
            return;
        }
        // far ones first, so the centre cover is on top while they slide past each other
        let mut covers = covers;
        covers.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
        for (d, item) in covers {
            let Item::Album(album) = item else { continue };
            let t = (1.0 - d.abs()).max(0.0);
            let size = COVER_SMALL + (COVER_BIG - COVER_SMALL) * t;
            let (cx, cy) = polar(COVER_R + 1.5 * t, d * COVER_STEP);
            let art = if placeholders {
                if t > 0.5 {
                    self.assets.cover_medium.clone()
                } else {
                    self.assets.cover_small.clone()
                }
            } else {
                let cover = self.lib.albums[album].cover;
                self.art(cover)
            };
            let r = rect_centred(cx, cy, size);
            s.image(&art, r, opacity);
            if self.is_playing(item) {
                s.fill(Rect::new(r.x - 13, (cy - 24.0).round() as i32, 2, 49), MARKER.with_opacity(opacity));
            }
        }
    }

    /// A two-column key/value page (the info sections).
    pub(crate) fn paint_info(&mut self, s: &mut Scene, rows: &[(String, String)], opacity: f32) {
        let n = rows.len() as f32;
        let centre = if rows.len() > 1 { CY + 8.0 } else { CY };
        for (i, (k, v)) in rows.iter().enumerate() {
            let y = centre + (i as f32 - (n - 1.0) / 2.0) * 33.0;
            let base = (y + 5.0).round() as i32;
            s.text(340, base, SMALL as u16, WHITE.with_opacity(opacity), Align::Left, k.clone());
            let v = fit(&mut self.font, v, SMALL as u16, 380.0);
            s.text(616, base, SMALL as u16, WHITE.with_opacity(opacity), Align::Left, v);
        }
    }

    fn paint_now_playing(&mut self, s: &mut Scene, opacity: f32) {
        if let Some(name) = self.plain_source.clone() {
            // A line-in source has no cover or track: just its name, where a title goes.
            s.text(608, 382, NP_SIZE, NP_GREY.with_opacity(opacity), Align::Left, name);
            return;
        }
        if let Some(e) = self.external.clone() {
            return self.paint_external(s, &e, opacity);
        }
        let Some(np) = self.now.clone() else {
            let cover = self.assets.cover_large.clone();
            s.image(&cover, Rect::new(55, 116, 512, 512), opacity);
            return;
        };
        let art = match &np.art {
            Some(a) => a.clone(),
            None if np.cover == crate::Cover::default() => self.assets.cover_large.clone(),
            None => self.art(np.cover),
        };
        s.image(&art, Rect::new(55, 116, 512, 512), opacity);
        // paused, PAUSE takes the title's place (stock, C5)
        let title = if np.playing { crate::text::numbered(np.number, &np.title) } else { "PAUSE".to_string() };
        for (i, line) in wrap(&mut self.font, &title, NP_SIZE, 240.0, 3).into_iter().enumerate() {
            s.text(608, 382 + (i as f32 * 38.5).round() as i32, NP_SIZE, NP_GREY.with_opacity(opacity), Align::Left, line);
        }
        let caption = match (np.artist.is_empty(), np.album.is_empty()) {
            (false, false) => format!("{} / {}", np.artist, np.album),
            (false, true) => np.artist.clone(),
            (true, _) => np.album.clone(),
        };
        let caption = fit(&mut self.font, &caption, SMALL as u16, 512.0);
        s.text(55, 652, SMALL as u16, CAPTION_GREY.with_opacity(opacity), Align::Left, caption);
    }

    /// Now-playing for an outside source (AirPlay), laid out like the library's: cover, title
    /// beside it, "artist / album" below; the source (and the sender) above the title. Paused,
    /// PAUSE takes the title's place, as on the library's.
    fn paint_external(&mut self, s: &mut Scene, e: &crate::External, opacity: f32) {
        let cover = e.cover.clone().unwrap_or_else(|| self.assets.cover_large.clone());
        s.image(&cover, Rect::new(55, 116, 512, 512), opacity);
        let mut header = e.source.clone();
        if !e.from.is_empty() {
            header = format!("{header} · {}", e.from);
        }
        let header = fit(&mut self.font, &header, SMALL as u16, 400.0);
        s.text(608, 340, SMALL as u16, CAPTION_GREY.with_opacity(opacity), Align::Left, header);
        let title = if e.paused {
            "PAUSE"
        } else if e.title.is_empty() {
            &e.source
        } else {
            &e.title
        };
        for (i, line) in wrap(&mut self.font, title, NP_SIZE, 240.0, 3).into_iter().enumerate() {
            s.text(608, 382 + (i as f32 * 38.5).round() as i32, NP_SIZE, NP_GREY.with_opacity(opacity), Align::Left, line);
        }
        let caption = match (e.artist.is_empty(), e.album.is_empty()) {
            (false, false) => format!("{} / {}", e.artist, e.album),
            (false, true) => e.artist.clone(),
            (true, _) => e.album.clone(),
        };
        let caption = fit(&mut self.font, &caption, SMALL as u16, 512.0);
        s.text(55, 652, SMALL as u16, CAPTION_GREY.with_opacity(opacity), Align::Left, caption);
    }

    /// The volume arc at the right edge, as the stock draws it ([`crate::volume`]): the arc
    /// uncovered from the bottom by a turning mask (here a crop at the row where the mask's edge
    /// crosses it), in the menu arc's colour at the beam; it fades in, stays after each change
    /// and fades out.
    fn paint_volume(&self, s: &mut Scene, now: Time) {
        let end = self.volume_shown_until + VOLUME_FADE;
        if now >= end || self.volume_shown_until == Time::ZERO {
            return;
        }
        let fade_in = now.saturating_sub(self.volume_shown_since).as_secs_f32() / crate::volume::FADE_IN.as_secs_f32();
        let fade_out = if now < self.volume_shown_until { 1.0 } else { (end - now).as_secs_f32() / VOLUME_FADE.as_secs_f32() };
        let opacity = fade_in.min(1.0) * fade_out;
        let img = self.assets.volume_arc.clone();
        let from = crate::volume::lit_from_row(self.volume_level_shown(now)).round().clamp(0.0, img.height as f32) as u32;
        let h = img.height - from;
        if h == 0 {
            return;
        }
        s.draw(ImageDraw {
            src: Rect::new(0, from as i32, img.width, h),
            dst: Rect::new(863, 100 + from as i32, img.width, h),
            image: img,
            opacity,
            blend: Blend::Add,
            tint: Some(crate::arc::colour_at(self.beam)),
            angle: 0.0,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_land_where_the_stock_ones_do() {
        let ui = Ui::new(crate::fake::Library::generate());
        let ys: Vec<(&str, i32)> = ui
            .label_angles()
            .into_iter()
            .map(|(z, a)| (ui.zones[z].name, (CY + LABEL_R * a.to_radians().sin()).round() as i32))
            .collect();
        // text centres on the stock screen
        let stock = [
            ("QUEUE", 735),
            ("FAVOURITES", 593),
            ("TITLES", 451),
            ("ALBUMS", 316),
            ("ARTISTS", 222),
            ("COVERS", 128),
            ("MODE", 32),
        ];
        for ((name, y), (sname, sy)) in ys.iter().zip(stock) {
            assert_eq!(*name, sname);
            assert!((y - sy).abs() <= 1, "{name} at {y}, stock {sy}");
        }
    }

    #[test]
    fn rows_follow_the_stock_curve() {
        // left edges of the rows around the centre on the stock screen: 666, 691, 730, 784
        for (d, x) in [(1.0, 666.0), (2.0, 691.0), (3.0, 730.0), (4.0, 784.0)] {
            let (px, _) = polar(LIST_R, d * LIST_STEP);
            assert!((px - x).abs() <= 6.0, "row {d}: {px} vs {x}");
        }
    }

    #[test]
    fn fit_and_wrap() {
        let mut f = Font::default_font();
        assert_eq!(fit(&mut f, "short", 16, 200.0), "short");
        let cut = fit(&mut f, "A rather long album title that will not fit", 16, 120.0);
        assert!(cut.ends_with('…') || cut.ends_with("..."));
        assert!(f.width(&cut, 16) <= 120);
        let lines = wrap(&mut f, "9 - Tintinnabulum - 09. Mein Weg Hat Gipfel Und Täler Und Mehr", 30, 240.0, 3);
        assert_eq!(lines.len(), 3);
    }
}
