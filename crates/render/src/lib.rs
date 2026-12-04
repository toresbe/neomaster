//! What the UI draws and how it gets to the screen.
//!
//! Every frame is a back-to-front list of a few primitive kinds ([`Primitive`]): fills, text and
//! images. Images may be scaled, cropped, tinted, faded and (for the pointer beam only) rotated;
//! the stock UI blends its arc, flare and volume textures additively, so [`Blend::Add`] exists
//! too. Backends implement [`Renderer`]. The XRender backend
//! ([`xrender::XRenderer`]) runs unchanged on the BM5's bare Xorg (openchrome) and in a window on
//! any X desktop, which is what `neomaster --sim` uses. A framebuffer blitter is the fallback if
//! openchrome's acceleration disappoints (milestone M0 decides).

pub mod blend;
pub mod damage;
pub mod glyphs;
pub mod image;
pub mod mailbox;
pub mod pacing;
#[cfg(feature = "xrender")]
pub mod xrender;

pub use glyphs::{Font, GlyphKey, DEFAULT_FONT};
pub use image::Image;

use std::sync::Arc;

/// Premultiplication happens in the backend; colours here are straight ARGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }
    /// The same colour at `opacity` (0.0-1.0) of its alpha.
    pub fn with_opacity(self, opacity: f32) -> Color {
        Color { a: (self.a as f32 * opacity.clamp(0.0, 1.0)).round() as u8, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// How an image lands on what is already drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Blend {
    /// Ordinary alpha blending.
    #[default]
    Over,
    /// `dst += src * alpha`: Direct3D's SrcAlpha/One, which the stock shaders use for the arc,
    /// the pointer flare and the volume arc.
    Add,
}

/// An image placed on screen. `src` (in image pixels) is scaled to `dst`; with `angle` set the
/// result turns by that many radians about the centre of `dst`.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageDraw {
    pub image: Arc<Image>,
    pub src: Rect,
    pub dst: Rect,
    pub opacity: f32,
    pub blend: Blend,
    /// Draw this colour through the image's alpha instead of the image's own colours (for white
    /// glow textures that the stock UI tints).
    pub tint: Option<Color>,
    pub angle: f32,
}

impl ImageDraw {
    /// The screen area the image covers, and the affine transform from that area's pixels to
    /// image pixels (`[a, b, c, d, e, f]`: `ix = a*x + b*y + c`, `iy = d*x + e*y + f`), which is
    /// the direction XRender transforms go.
    pub fn placement(&self) -> (Rect, [f64; 6]) {
        let d = self;
        let sx = d.src.w as f64 / d.dst.w as f64;
        let sy = d.src.h as f64 / d.dst.h as f64;
        if d.angle == 0.0 {
            return (d.dst, [sx, 0.0, d.src.x as f64, 0.0, sy, d.src.y as f64]);
        }
        let (cx, cy) = (d.dst.x as f64 + d.dst.w as f64 / 2.0, d.dst.y as f64 + d.dst.h as f64 / 2.0);
        let (s, c) = (d.angle as f64).sin_cos();
        let (hw, hh) = (d.dst.w as f64 / 2.0, d.dst.h as f64 / 2.0);
        let ex = (hw * c).abs() + (hh * s).abs();
        let ey = (hw * s).abs() + (hh * c).abs();
        let (bx, by) = ((cx - ex).floor(), (cy - ey).floor());
        // area pixel (i, j) -> screen (bx + i, by + j) -> rotate by -angle about the centre
        // -> dst-local -> image
        let (ox, oy) = (bx - cx, by - cy);
        let (icx, icy) = (d.src.x as f64 + d.src.w as f64 / 2.0, d.src.y as f64 + d.src.h as f64 / 2.0);
        let m = [c * sx, s * sx, (c * ox + s * oy) * sx + icx, -s * sy, c * sy, (-s * ox + c * oy) * sy + icy];
        let area = Rect::new(bx as i32, by as i32, (2.0 * ex).ceil() as u32 + 1, (2.0 * ey).ceil() as u32 + 1);
        (area, m)
    }

    /// Rectangles that together cover every pixel the image can change: where its visible
    /// (not fully transparent) part lands, and for a rotated image horizontal strips that each
    /// span only the turned part, which on a diagonal is a fraction of the bounding box. Damage
    /// built from them redraws (and the X server composites) that much less.
    pub fn cover(&self, out: &mut Vec<Rect>) {
        let d = self;
        let (area, _) = self.placement();
        // The visible part of `src`, a texel wider all round for bilinear filtering.
        let Some(v) = d.image.visible() else { return };
        let (sx0, sy0) = (d.src.x as f64, d.src.y as f64);
        let (sx1, sy1) = (sx0 + d.src.w as f64, sy0 + d.src.h as f64);
        let vx0 = (v.x as f64 - 1.0).max(sx0);
        let vy0 = (v.y as f64 - 1.0).max(sy0);
        let vx1 = (v.x as f64 + v.w as f64 + 1.0).min(sx1);
        let vy1 = (v.y as f64 + v.h as f64 + 1.0).min(sy1);
        if vx1 <= vx0 || vy1 <= vy0 {
            return;
        }
        // That part in dst-local coordinates, about the centre of `dst`.
        let (kx, ky) = (d.dst.w as f64 / d.src.w as f64, d.dst.h as f64 / d.src.h as f64);
        let (hw, hh) = (d.dst.w as f64 / 2.0, d.dst.h as f64 / 2.0);
        let (lx0, lx1) = ((vx0 - sx0) * kx - hw, (vx1 - sx0) * kx - hw);
        let (ly0, ly1) = ((vy0 - sy0) * ky - hh, (vy1 - sy0) * ky - hh);
        let (cx, cy) = (d.dst.x as f64 + hw, d.dst.y as f64 + hh);
        let clip = |x0: f64, y0: f64, x1: f64, y1: f64| -> Option<Rect> {
            let x0 = (x0.floor() as i64 - COVER_PAD).max(area.x as i64);
            let y0 = (y0.floor() as i64 - COVER_PAD).max(area.y as i64);
            let x1 = (x1.ceil() as i64 + COVER_PAD).min(area.x as i64 + area.w as i64);
            let y1 = (y1.ceil() as i64 + COVER_PAD).min(area.y as i64 + area.h as i64);
            (x1 > x0 && y1 > y0).then(|| Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32))
        };
        if d.angle == 0.0 {
            out.extend(clip(cx + lx0, cy + ly0, cx + lx1, cy + ly1));
            return;
        }
        // Screen = centre + R(angle) * local (the inverse of placement's transform).
        let (s, c) = (d.angle as f64).sin_cos();
        let corners =
            [(lx0, ly0), (lx1, ly0), (lx1, ly1), (lx0, ly1)].map(|(lx, ly)| (cx + c * lx - s * ly, cy + s * lx + c * ly));
        let top = corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let bottom = corners.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        let strips = (((bottom - top) / COVER_STRIP_MIN as f64) as u32).clamp(1, COVER_STRIPS);
        for i in 0..strips {
            let y0 = top + (bottom - top) * i as f64 / strips as f64;
            let y1 = top + (bottom - top) * (i + 1) as f64 / strips as f64;
            // The turned rectangle's x extent between y0 and y1: its corners inside the band,
            // and where its edges cross the band's top and bottom.
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            let mut take = |x: f64| {
                lo = lo.min(x);
                hi = hi.max(x);
            };
            for k in 0..4 {
                let (ax, ay) = corners[k];
                let (bx, by) = corners[(k + 1) % 4];
                if (y0..=y1).contains(&ay) {
                    take(ax);
                }
                for y in [y0, y1] {
                    if (ay - y) * (by - y) < 0.0 {
                        take(ax + (bx - ax) * (y - ay) / (by - ay));
                    }
                }
            }
            if lo <= hi {
                out.extend(clip(lo, y0, hi, y1));
            }
        }
    }
}

/// Strips [`ImageDraw::cover`] cuts a rotated image's box into, at most, and their least height.
const COVER_STRIPS: u32 = 6;
const COVER_STRIP_MIN: u32 = 24;
/// Pixels added around each rectangle, for rounding.
const COVER_PAD: i64 = 2;

#[derive(Clone, Debug, PartialEq)]
pub enum Primitive {
    /// Solid or translucent rectangle (highlight bar, placeholder tile, dimming).
    Fill {
        rect: Rect,
        color: Color,
    },
    /// A run of text from the glyph atlas. `x`/`y` is the anchor on the baseline.
    Text {
        x: i32,
        y: i32,
        size: u16,
        color: Color,
        align: Align,
        text: String,
    },
    Image(ImageDraw),
}

/// One frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub background: Color,
    pub items: Vec<Primitive>,
    /// Images likely in one of the next frames, most likely first. Not drawn: a backend may
    /// upload them while it waits for this frame to be shown.
    pub upcoming: Vec<Arc<Image>>,
}

impl Scene {
    pub fn new(background: Color) -> Scene {
        Scene { background, ..Scene::default() }
    }
    pub fn fill(&mut self, rect: Rect, color: Color) {
        self.items.push(Primitive::Fill { rect, color });
    }
    pub fn text(&mut self, x: i32, y: i32, size: u16, color: Color, align: Align, text: impl Into<String>) {
        self.items.push(Primitive::Text { x, y, size, color, align, text: text.into() });
    }
    /// The whole image scaled into `dst`, blended over.
    pub fn image(&mut self, image: &Arc<Image>, dst: Rect, opacity: f32) {
        self.draw(ImageDraw {
            src: image.rect(),
            image: image.clone(),
            dst,
            opacity,
            blend: Blend::Over,
            tint: None,
            angle: 0.0,
        });
    }
    pub fn draw(&mut self, d: ImageDraw) {
        if d.opacity > 0.0 && d.dst.w > 0 && d.dst.h > 0 && d.src.w > 0 && d.src.h > 0 {
            self.items.push(Primitive::Image(d));
        }
    }
}

/// The BeoSound 5 screen.
pub const SCREEN_WIDTH: u16 = 1024;
pub const SCREEN_HEIGHT: u16 = 768;

pub trait Renderer {
    type Error: std::error::Error + Send + Sync + 'static;
    /// Draw one frame and show it.
    fn render(&mut self, scene: &Scene) -> Result<(), Self::Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 601x101 beam whose rows `rows` are visible.
    fn beam(angle: f32, rows: std::ops::Range<u32>) -> ImageDraw {
        let image = Image::from_fn(601, 101, |_, y| [255, 255, 255, if rows.contains(&(y as u32)) { 200 } else { 0 }]);
        ImageDraw {
            image,
            src: Rect::new(0, 0, 601, 101),
            dst: Rect::new(200, 300, 601, 101),
            opacity: 1.0,
            blend: Blend::Add,
            tint: None,
            angle,
        }
    }

    fn inside(r: &Rect, x: f64, y: f64) -> bool {
        x >= r.x as f64 && x < r.x as f64 + r.w as f64 && y >= r.y as f64 && y < r.y as f64 + r.h as f64
    }

    #[test]
    fn cover_holds_the_visible_image_in_much_less_than_its_box() {
        for rows in [0..101, 13..82] {
            for angle in [0.0f32, 0.1, 0.35, 0.8, -0.6, 1.4, 2.5] {
                let d = beam(angle, rows.clone());
                let (area, m) = d.placement();
                let mut rects = Vec::new();
                d.cover(&mut rects);
                // Every area pixel whose bilinear footprint reaches a visible texel is covered.
                for j in 0..area.h {
                    for i in 0..area.w {
                        let (x, y) = (i as f64 + 0.5, j as f64 + 0.5);
                        let ix = m[0] * x + m[1] * y + m[2];
                        let iy = m[3] * x + m[4] * y + m[5];
                        let (ry0, ry1) = (rows.start as f64 - 1.0, rows.end as f64 + 1.0);
                        if (-1.0..602.0).contains(&ix) && (ry0..ry1).contains(&iy) {
                            let (sx, sy) = (area.x as f64 + x, area.y as f64 + y);
                            assert!(rects.iter().any(|r| inside(r, sx, sy)), "angle {angle}: ({sx}, {sy}) not covered");
                        }
                    }
                }
                let covered: u64 = rects.iter().map(|r| r.w as u64 * r.h as u64).sum();
                let boxed = area.w as u64 * area.h as u64;
                if angle.abs() > 0.3 && angle.abs() < 1.3 {
                    assert!(covered * 10 < boxed * 6, "angle {angle}: cover {covered} of box {boxed}");
                }
                assert!(covered <= boxed + 4 * 601, "angle {angle}: cover {covered} of box {boxed}");
            }
        }
    }

    #[test]
    fn cover_shrinks_to_the_visible_part() {
        let mut full = Vec::new();
        beam(0.0, 0..101).cover(&mut full);
        assert_eq!(full, vec![beam(0.0, 0..101).placement().0]);
        let mut part = Vec::new();
        beam(0.0, 13..82).cover(&mut part);
        assert_eq!(part, vec![Rect::new(200, 300 + 12 - 2, 601, 69 + 2 + 4)]);
        let mut none = Vec::new();
        beam(0.7, 0..0).cover(&mut none);
        assert!(none.is_empty(), "a fully transparent image changes nothing");
    }
}
