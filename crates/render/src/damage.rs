//! Which parts of the screen a new scene changes, so a backend redraws and presents only those.
//!
//! On the BM5 a whole 1024x768 frame costs the X server 30-50 ms, most of it proportional to
//! the area touched (pixman, and EXA copying pixmaps between video and system memory). Moving
//! the pointer changes the beam, the flare and a label or two, about a quarter of the screen.
//!
//! The rule is conservative: an item that differs from the one at the same place in the
//! previous scene damages its old and its new cover (its bounds, or for a rotated image strips
//! along it); when items were added or removed, every item between the common start and the
//! common end does. Everything drawn inside the damage is drawn again, clipped to it, so
//! overlapping unchanged items come out right.
//!
//! Rectangles are merged where that adds little area: the X server composites each item once
//! per clip rectangle it touches, so many small rectangles cost CPU, but a merge that fills in
//! the empty corners of a diagonal costs the 3D engine far more.

use crate::{Primitive, Rect, Scene};

/// Rectangles closer than this are merged when the merged one adds at most MERGE_WASTE of their
/// area (plus MERGE_SLACK pixels) that neither covered.
const MERGE_GAP: i64 = 16;
const MERGE_WASTE: f64 = 0.25;
const MERGE_SLACK: u64 = 2048;
/// Past this many rectangles, the pair whose merge wastes least is merged until it fits.
const MAX_RECTS: usize = 12;
/// Above this share of the screen, redraw all of it.
const FULL_SHARE: f64 = 0.6;

#[derive(Clone, Debug, PartialEq)]
pub enum Damage {
    /// Nothing changed.
    None,
    /// Redraw everything.
    Full,
    /// Redraw these rectangles (inside the screen; they may overlap).
    Rects(Vec<Rect>),
}

impl Damage {
    /// Pixels to redraw.
    pub fn area(&self, screen: Rect) -> u64 {
        match self {
            Damage::None => 0,
            Damage::Full => area(screen),
            Damage::Rects(r) => r.iter().map(|r| area(*r)).sum(),
        }
    }
}

/// What changes from `prev` (the frame on screen, if any) to `next`. `cover` adds rectangles
/// that hold every pixel an item can touch.
pub fn between(prev: Option<&Scene>, next: &Scene, screen: Rect, mut cover: impl FnMut(&Primitive, &mut Vec<Rect>)) -> Damage {
    let Some(prev) = prev else { return Damage::Full };
    if prev.background != next.background {
        return Damage::Full;
    }
    let mut rects = Vec::new();
    let (a, b) = (&prev.items, &next.items);
    if a.len() == b.len() {
        for (x, y) in a.iter().zip(b) {
            if x != y {
                cover(x, &mut rects);
                cover(y, &mut rects);
            }
        }
    } else {
        let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let max_end = a.len().min(b.len()) - start;
        let end = a.iter().rev().zip(b.iter().rev()).take(max_end).take_while(|(x, y)| x == y).count();
        for item in a[start..a.len() - end].iter().chain(&b[start..b.len() - end]) {
            cover(item, &mut rects);
        }
    }
    let rects: Vec<Rect> = rects.into_iter().filter_map(|r| clip(r, screen)).collect();
    if rects.is_empty() {
        return Damage::None;
    }
    let rects = merge(rects);
    if union_area(&rects) as f64 > FULL_SHARE * area(screen) as f64 {
        return Damage::Full;
    }
    Damage::Rects(rects)
}

fn area(r: Rect) -> u64 {
    r.w as u64 * r.h as u64
}

fn edges(r: Rect) -> (i64, i64, i64, i64) {
    (r.x as i64, r.y as i64, r.x as i64 + r.w as i64, r.y as i64 + r.h as i64)
}

fn from_edges(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)
}

fn clip(r: Rect, screen: Rect) -> Option<Rect> {
    let (ax0, ay0, ax1, ay1) = edges(r);
    let (bx0, by0, bx1, by1) = edges(screen);
    let (x0, y0, x1, y1) = (ax0.max(bx0), ay0.max(by0), ax1.min(bx1), ay1.min(by1));
    (x1 > x0 && y1 > y0).then(|| from_edges(x0, y0, x1, y1))
}

fn near(a: Rect, b: Rect) -> bool {
    let (ax0, ay0, ax1, ay1) = edges(a);
    let (bx0, by0, bx1, by1) = edges(b);
    ax0 <= bx1 + MERGE_GAP && bx0 <= ax1 + MERGE_GAP && ay0 <= by1 + MERGE_GAP && by0 <= ay1 + MERGE_GAP
}

fn union(a: Rect, b: Rect) -> Rect {
    let (ax0, ay0, ax1, ay1) = edges(a);
    let (bx0, by0, bx1, by1) = edges(b);
    from_edges(ax0.min(bx0), ay0.min(by0), ax1.max(bx1), ay1.max(by1))
}

fn intersection(a: Rect, b: Rect) -> u64 {
    let (ax0, ay0, ax1, ay1) = edges(a);
    let (bx0, by0, bx1, by1) = edges(b);
    let (w, h) = (ax1.min(bx1) - ax0.max(bx0), ay1.min(by1) - ay0.max(by0));
    if w > 0 && h > 0 {
        (w * h) as u64
    } else {
        0
    }
}

/// Area the union of `a` and `b` covers that neither does.
fn waste(a: Rect, b: Rect) -> u64 {
    (area(union(a, b)) + intersection(a, b)).saturating_sub(area(a) + area(b))
}

fn cheap_merge(a: Rect, b: Rect) -> bool {
    near(a, b) && waste(a, b) as f64 <= MERGE_WASTE * (area(a) + area(b)) as f64 + MERGE_SLACK as f64
}

fn merge(mut rects: Vec<Rect>) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    while let Some(mut r) = rects.pop() {
        // Grow r while something in `out` merges cheaply with it; then keep it.
        while let Some(i) = out.iter().position(|o| *o == r || cheap_merge(*o, r)) {
            r = union(r, out.swap_remove(i));
        }
        out.push(r);
    }
    while out.len() > MAX_RECTS {
        let mut best = (u64::MAX, 0, 1);
        for i in 0..out.len() {
            for j in i + 1..out.len() {
                let w = waste(out[i], out[j]);
                if w < best.0 {
                    best = (w, i, j);
                }
            }
        }
        let (_, i, j) = best;
        let b = out.swap_remove(j);
        out[i] = union(out[i], b);
    }
    out
}

/// Pixels covered by at least one of `rects` (they may overlap).
fn union_area(rects: &[Rect]) -> u64 {
    // Sweep the distinct x edges; in each column band add up the merged y intervals.
    let mut xs: Vec<i64> = rects.iter().flat_map(|r| [edges(*r).0, edges(*r).2]).collect();
    xs.sort_unstable();
    xs.dedup();
    let mut total = 0;
    for w in xs.windows(2) {
        let (x0, x1) = (w[0], w[1]);
        let mut ys: Vec<(i64, i64)> = rects
            .iter()
            .map(|r| edges(*r))
            .filter(|&(rx0, _, rx1, _)| rx0 <= x0 && rx1 >= x1)
            .map(|(_, y0, _, y1)| (y0, y1))
            .collect();
        ys.sort_unstable();
        let (mut covered, mut end) = (0, i64::MIN);
        for (y0, y1) in ys {
            let y0 = y0.max(end);
            if y1 > y0 {
                covered += y1 - y0;
                end = y1;
            }
        }
        total += covered as u64 * (x1 - x0) as u64;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, Primitive};

    const SCREEN: Rect = Rect::new(0, 0, 1024, 768);

    fn fill(x: i32, y: i32, w: u32, h: u32) -> Primitive {
        Primitive::Fill { rect: Rect::new(x, y, w, h), color: Color::WHITE }
    }

    fn scene(items: Vec<Primitive>) -> Scene {
        Scene { background: Color::BLACK, items, ..Scene::default() }
    }

    fn bounds(p: &Primitive, out: &mut Vec<Rect>) {
        out.push(match p {
            Primitive::Fill { rect, .. } => *rect,
            _ => SCREEN,
        })
    }

    #[test]
    fn first_frame_and_new_background_are_full() {
        let s = scene(vec![fill(0, 0, 10, 10)]);
        assert_eq!(between(None, &s, SCREEN, bounds), Damage::Full);
        let mut t = s.clone();
        t.background = Color::WHITE;
        assert_eq!(between(Some(&s), &t, SCREEN, bounds), Damage::Full);
    }

    #[test]
    fn same_scene_is_nothing() {
        let s = scene(vec![fill(0, 0, 10, 10), fill(100, 100, 10, 10)]);
        assert_eq!(between(Some(&s), &s.clone(), SCREEN, bounds), Damage::None);
    }

    #[test]
    fn a_moved_item_damages_where_it_was_and_where_it_is() {
        let a = scene(vec![fill(0, 0, 10, 10), fill(100, 100, 10, 10), fill(500, 500, 10, 10)]);
        let b = scene(vec![fill(0, 0, 10, 10), fill(300, 100, 10, 10), fill(500, 500, 10, 10)]);
        let Damage::Rects(mut r) = between(Some(&a), &b, SCREEN, bounds) else { panic!() };
        r.sort_by_key(|r| r.x);
        assert_eq!(r, vec![Rect::new(100, 100, 10, 10), Rect::new(300, 100, 10, 10)]);
    }

    #[test]
    fn an_inserted_item_damages_only_the_middle() {
        let a = scene(vec![fill(0, 0, 10, 10), fill(500, 500, 10, 10)]);
        let b = scene(vec![fill(0, 0, 10, 10), fill(200, 200, 10, 10), fill(500, 500, 10, 10)]);
        assert_eq!(between(Some(&a), &b, SCREEN, bounds), Damage::Rects(vec![Rect::new(200, 200, 10, 10)]));
        assert_eq!(between(Some(&b), &a, SCREEN, bounds), Damage::Rects(vec![Rect::new(200, 200, 10, 10)]));
    }

    #[test]
    fn near_rects_merge_and_offscreen_parts_are_cut() {
        let a = scene(vec![fill(0, 0, 10, 10), fill(-50, 700, 100, 100)]);
        let b = scene(vec![fill(15, 0, 10, 10), fill(-40, 700, 100, 100)]);
        let Damage::Rects(mut r) = between(Some(&a), &b, SCREEN, bounds) else { panic!() };
        r.sort_by_key(|r| r.y);
        assert_eq!(r, vec![Rect::new(0, 0, 25, 10), Rect::new(0, 700, 60, 68)]);
    }

    #[test]
    fn most_of_the_screen_is_full() {
        let a = scene(vec![fill(0, 0, 1000, 700)]);
        let b = scene(vec![fill(1, 0, 1000, 700)]);
        assert_eq!(between(Some(&a), &b, SCREEN, bounds), Damage::Full);
    }

    #[test]
    fn strips_along_a_diagonal_stay_apart() {
        // A staircase: neighbours touch, but their union would be mostly empty.
        let steps: Vec<Primitive> = (0..5).map(|i| fill(100 + 80 * i, 100 + 40 * i, 100, 44)).collect();
        let a = scene(vec![]);
        let b = scene(steps);
        let Damage::Rects(r) = between(Some(&a), &b, SCREEN, bounds) else { panic!() };
        assert_eq!(r.len(), 5);
    }

    #[test]
    fn too_many_rects_merge_where_it_wastes_least() {
        let mut items: Vec<Primitive> = (0..14).map(|i| fill(70 * i, 0, 10, 10)).collect();
        // Two that nearly touch (but too far apart to merge on their own).
        items.push(fill(0, 700, 10, 10));
        items.push(fill(0, 727, 10, 10));
        let Damage::Rects(r) = between(Some(&scene(vec![])), &scene(items), SCREEN, bounds) else { panic!() };
        assert_eq!(r.len(), MAX_RECTS);
        assert!(r.contains(&Rect::new(0, 700, 10, 37)));
    }

    #[test]
    fn union_area_counts_overlap_once() {
        let r = [Rect::new(0, 0, 10, 10), Rect::new(5, 5, 10, 10), Rect::new(100, 100, 1, 1)];
        assert_eq!(union_area(&r), 100 + 100 - 25 + 1);
    }
}
