//! Blending two scenes into one, for motion that is sampled faster than the panel shows.
//!
//! The exact way is to render both scenes and average the pixels (`XRenderer::render_blend`),
//! which costs a second render and a full-area composite. Here the two scenes are merged
//! item by item into one scene that renders in a single pass:
//!
//! - items that are the same in both stay as they are;
//! - items that differ only in colour or opacity (a label lighting up, a fade) get the
//!   average colour or opacity;
//! - anything else (an item that moved, appeared or vanished) is drawn from the earlier scene at
//!   half strength and then from the newer one: at half strength for additive images, at full
//!   strength for the rest (see `newer_part`).
//!
//! For additively blended images (the pointer beam and flare) the result is exactly the
//! average. An opaque item that moved leaves an exact half-strength trail where only its
//! earlier position was; where the two overlap it shows the newer one.

use crate::{Blend, Color, ImageDraw, Primitive, Scene};

/// A scene that looks like the average of `earlier` and `newer`.
pub fn blend(earlier: &Scene, newer: &Scene) -> Scene {
    if earlier.background != newer.background {
        return newer.clone();
    }
    let (a, b) = (&earlier.items, &newer.items);
    let mut items = Vec::with_capacity(b.len() + 8);
    if a.len() == b.len() {
        for (x, y) in a.iter().zip(b) {
            merge(x, y, &mut items);
        }
    } else {
        let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let max_end = a.len().min(b.len()) - start;
        let end = a.iter().rev().zip(b.iter().rev()).take(max_end).take_while(|(x, y)| x == y).count();
        items.extend_from_slice(&b[..start]);
        items.extend(a[start..a.len() - end].iter().map(half));
        items.extend(b[start..b.len() - end].iter().map(newer_part));
        items.extend_from_slice(&b[b.len() - end..]);
    }
    Scene { background: newer.background, items, upcoming: newer.upcoming.clone() }
}

fn merge(x: &Primitive, y: &Primitive, out: &mut Vec<Primitive>) {
    if x == y {
        out.push(y.clone());
        return;
    }
    match (x, y) {
        (Primitive::Fill { rect: r1, color: c1 }, Primitive::Fill { rect: r2, color: c2 }) if r1 == r2 => {
            out.push(Primitive::Fill { rect: *r2, color: mid(*c1, *c2) });
        }
        (
            Primitive::Text { x: x1, y: y1, size: s1, color: c1, align: a1, text: t1 },
            Primitive::Text { x: x2, y: y2, size: s2, color: c2, align: a2, text: t2 },
        ) if (x1, y1, s1, a1, t1) == (x2, y2, s2, a2, t2) => {
            out.push(Primitive::Text { x: *x2, y: *y2, size: *s2, color: mid(*c1, *c2), align: *a2, text: t2.clone() });
        }
        (Primitive::Image(d1), Primitive::Image(d2)) if same_shape(d1, d2) => {
            out.push(Primitive::Image(ImageDraw {
                opacity: (d1.opacity + d2.opacity) / 2.0,
                tint: match (d1.tint, d2.tint) {
                    (Some(t1), Some(t2)) => Some(mid(t1, t2)),
                    (_, t) => t,
                },
                ..d2.clone()
            }));
        }
        _ => {
            out.push(half(x));
            out.push(newer_part(y));
        }
    }
}

/// How the newer scene's version of a changed item is drawn: additive items at half strength
/// (with the earlier one also at half, the sum is the average), others at full strength over
/// the earlier one at half. For an opaque item that moved a little, that is exact where only
/// the earlier one was, and off by half the difference between the two where they overlap
/// (small when the content barely shifted); drawing both at half would let a quarter of the
/// background show through the whole overlap.
fn newer_part(p: &Primitive) -> Primitive {
    match half(p) {
        // Over black (the UI's background) the earlier image at half Over plus the newer one at
        // half Add is exactly the average, overlapping or not. Text and fills often sit on
        // something lighter (the highlight bar), where Add would overshoot: both at half Over.
        Primitive::Image(d) => Primitive::Image(ImageDraw { blend: Blend::Add, ..d }),
        other => other,
    }
}

fn same_shape(a: &ImageDraw, b: &ImageDraw) -> bool {
    a.image == b.image
        && a.src == b.src
        && a.dst == b.dst
        && a.blend == b.blend
        && a.angle == b.angle
        && a.tint.is_some() == b.tint.is_some()
}

fn mid(a: Color, b: Color) -> Color {
    let m = |p: u8, q: u8| (p as u16 + q as u16).div_ceil(2) as u8;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) }
}

/// The item at half strength.
fn half(p: &Primitive) -> Primitive {
    match p {
        Primitive::Fill { rect, color } => Primitive::Fill { rect: *rect, color: color.with_opacity(0.5) },
        Primitive::Text { x, y, size, color, align, text } => {
            Primitive::Text { x: *x, y: *y, size: *size, color: color.with_opacity(0.5), align: *align, text: text.clone() }
        }
        Primitive::Image(d) => Primitive::Image(ImageDraw { opacity: d.opacity * 0.5, ..d.clone() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Align, Image, Rect};

    fn beam(angle: f32, img: &std::sync::Arc<Image>) -> Primitive {
        Primitive::Image(ImageDraw {
            image: img.clone(),
            src: img.rect(),
            dst: Rect::new(100, 100, 60, 10),
            opacity: 0.9,
            blend: Blend::Add,
            tint: Some(Color::rgb(0, 100, 255)),
            angle,
        })
    }

    #[test]
    fn same_items_stay_and_colour_changes_average() {
        let img = Image::from_fn(4, 4, |_, _| [255, 255, 255, 255]);
        let label = |c| Primitive::Text { x: 5, y: 5, size: 20, color: c, align: Align::Left, text: "ALBUMS".into() };
        let a = Scene {
            background: Color::BLACK,
            items: vec![label(Color::rgb(128, 128, 128)), beam(0.1, &img)],
            ..Scene::default()
        };
        let b = Scene { background: Color::BLACK, items: vec![label(Color::WHITE), beam(0.1, &img)], ..Scene::default() };
        let m = blend(&a, &b);
        assert_eq!(m.items.len(), 2);
        assert_eq!(m.items[0], label(Color::rgb(192, 192, 192)));
        assert_eq!(m.items[1], beam(0.1, &img));
    }

    #[test]
    fn moved_items_are_drawn_twice_at_half_strength() {
        let img = Image::from_fn(4, 4, |_, _| [255, 255, 255, 255]);
        let a = Scene { background: Color::BLACK, items: vec![beam(0.1, &img)], ..Scene::default() };
        let b = Scene { background: Color::BLACK, items: vec![beam(0.2, &img)], ..Scene::default() };
        let m = blend(&a, &b);
        assert_eq!(m.items.len(), 2);
        for (item, angle) in m.items.iter().zip([0.1, 0.2]) {
            let Primitive::Image(d) = item else { panic!() };
            assert_eq!((d.angle, d.opacity, d.blend), (angle, 0.45, Blend::Add));
        }
    }

    #[test]
    fn inserted_items_are_drawn_from_the_newer_scene() {
        let fill = |x| Primitive::Fill { rect: Rect::new(x, 0, 10, 10), color: Color::WHITE };
        let a = Scene { background: Color::BLACK, items: vec![fill(0), fill(50)], ..Scene::default() };
        let b = Scene { background: Color::BLACK, items: vec![fill(0), fill(20), fill(50)], ..Scene::default() };
        let m = blend(&a, &b);
        let added = Primitive::Fill { rect: Rect::new(20, 0, 10, 10), color: Color::WHITE.with_opacity(0.5) };
        assert_eq!(m.items, vec![fill(0), added, fill(50)]);
    }
}
