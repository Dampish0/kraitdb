//! Paths, polygons and circles.
use super::*;
use super::lines::*;

/// The segments of a path: between neighbours, and back to the start if closed.
pub(super) fn edges(points: &[P], closed: bool) -> impl Iterator<Item = (P, P)> + '_ {
    let last = if closed { points.last().copied() } else { None };
    let first = last.zip(points.first().copied());
    first.into_iter().chain(points.iter().copied().zip(points.iter().copied().skip(1)))
}

/// Which way the edge to (x, y) from (px, py) crosses the positive x axis,
/// or `None` if the origin is on it.
fn crossing(x: f64, y: f64, px: f64, py: f64) -> Result<Option<i64>> {
    if zero(y) {
        if zero(x) { return Ok(None); }
        if gt(x, 0.0) {
            if zero(py) { return Ok(if gt(px, 0.0) { Some(0) } else { None }); }
            return Ok(Some(if lt(py, 0.0) { 1 } else { -1 }));
        }
        if zero(py) { return Ok(if lt(px, 0.0) { Some(0) } else { None }); }
        return Ok(Some(0));
    }
    let sign: i64 = if gt(y, 0.0) { 1 } else { -1 };
    if zero(py) { return Ok(Some(if lt(px, 0.0) { 0 } else { sign })); }
    if (sign < 0 && lt(py, 0.0)) || (sign > 0 && gt(py, 0.0)) { return Ok(Some(0)); }
    if ge(x, 0.0) && gt(px, 0.0) { return Ok(Some(sign.saturating_mul(2))); }
    if lt(x, 0.0) && le(px, 0.0) { return Ok(Some(0)); }
    let z = sub(mul(sub(x, px)?, y)?, mul(sub(y, py)?, x)?)?;
    if zero(z) { return Ok(None); }
    if (sign < 0 && lt(z, 0.0)) || (sign > 0 && gt(z, 0.0)) { return Ok(Some(0)); }
    Ok(Some(sign.saturating_mul(2)))
}

/// `point_inside`: 0 outside, 1 inside, 2 on the outline.
pub(super) fn inside(p: P, points: &[P]) -> Result<u8> {
    let mut total = 0i64;
    for (a, b) in edges(points, true) {
        match crossing(sub(b.x, p.x)?, sub(b.y, p.y)?, sub(a.x, p.x)?, sub(a.y, p.y)?)? {
            Some(n) => total = total.saturating_add(n),
            None => return Ok(2),
        }
    }
    Ok(u8::from(total != 0))
}

pub(super) fn on_path(p: P, closed: bool, points: &[P]) -> Result<bool> {
    if closed { return Ok(inside(p, points)? != 0); }
    for (a, b) in edges(points, false) {
        if seg_holds(a, b, p)? { return Ok(true); }
    }
    Ok(false)
}

/// The distance from a point to the nearest segment of a path.
pub(super) fn path_point(points: &[P], closed: bool, p: P) -> Result<Option<f64>> {
    if let [only] = points { return Ok(Some(distance(*only, p)?)); }
    let mut best: Option<f64> = None;
    for (a, b) in edges(points, closed) {
        let d = seg_near(a, b, p)?.0;
        if best.map_or(true, |m| below(d, m)) { best = Some(d); }
    }
    Ok(best)
}

pub(super) fn path_path(a: &[P], a_closed: bool, b: &[P], b_closed: bool) -> Result<Option<f64>> {
    let mut best: Option<f64> = None;
    let mut work = 0usize;
    for first in edges(a, a_closed) {
        for second in edges(b, b_closed) {
            work = work.saturating_add(1);
            if work > MAX_WORK { return Err(complex()); }
            let d = seg_near_seg(first, second)?.0;
            if best.map_or(true, |m| below(d, m)) { best = Some(d); }
        }
    }
    Ok(best)
}

const MAX_WORK: usize = 4_000_000;

fn complex() -> SqlError { error("54001", "stack depth limit exceeded") }

/// Whether any segment of one outline crosses one of the other.
fn any_crossing(a: &[P], a_closed: bool, b: &[P], b_closed: bool) -> Result<bool> {
    let mut work = 0usize;
    for first in edges(a, a_closed) {
        for second in edges(b, b_closed) {
            work = work.saturating_add(1);
            if work > MAX_WORK { return Err(complex()); }
            if seg_cross(first, second)?.is_some() { return Ok(true); }
        }
    }
    Ok(false)
}

pub(super) fn path_meets(a: &[P], a_closed: bool, b: &[P], b_closed: bool) -> Result<bool> {
    if !box_overlap(bounds(a), bounds(b)) { return Ok(false); }
    any_crossing(a, a_closed, b, b_closed)
}

/// The area a closed path encloses.
pub(super) fn area(points: &[P]) -> Result<f64> {
    let mut sum = 0.0;
    for (a, b) in edges(points, true) {
        sum = add(sum, mul(a.x, b.y)?)?;
        sum = sub(sum, mul(a.y, b.x)?)?;
    }
    div(sum.abs(), 2.0)
}

pub(super) fn length(points: &[P], closed: bool) -> Result<f64> {
    let mut sum = 0.0;
    for (a, b) in edges(points, closed) { sum = add(sum, distance(a, b)?)?; }
    Ok(sum)
}

pub(super) fn center(points: &[P]) -> Result<P> {
    let mut sum = P::default();
    for p in points { sum = point_add(sum, *p)?; }
    let n = points.len() as f64;
    Ok(P { x: div(sum.x, n)?, y: div(sum.y, n)? })
}

/// The circle about the middle of the corners, through them on average.
pub(super) fn around(points: &[P]) -> Result<Geo> {
    let c = center(points)?;
    let mut sum = 0.0;
    for p in points { sum = add(sum, distance(*p, c)?)?; }
    Ok(Geo::Circle(c, div(sum, points.len() as f64)?))
}

pub(super) fn circle_polygon(count: i64, c: P, radius: f64) -> Result<Geo> {
    if zero(radius) { return Err(error("0A000", "cannot convert circle with radius zero to polygon")); }
    if count < 2 { return Err(error("22023", "must request at least 2 points")); }
    if count > 100_000 { return Err(error("54000", "too many points requested")); }
    let step = div(2.0 * std::f64::consts::PI, count as f64)?;
    let mut out = Vec::new();
    for i in 0..count {
        let angle = mul(i as f64, step)?;
        out.push(P { x: sub(c.x, mul(radius, angle.cos())?)?, y: add(c.y, mul(radius, angle.sin())?)? });
    }
    Ok(Geo::Polygon(out))
}

/// Whether two outlines hold the same corners in the same cycle, either way round.
pub(super) fn same_polygon(a: &[P], b: &[P]) -> Result<bool> {
    if a.len() != b.len() { return Ok(false); }
    let n = a.len();
    let mut work = 0usize;
    for start in 0..n {
        for backwards in [false, true] {
            let mut all = true;
            for (i, p) in a.iter().enumerate() {
                work = work.saturating_add(1);
                if work > MAX_WORK { return Err(complex()); }
                let at = if backwards { start.saturating_add(n).saturating_sub(i) } else { start.saturating_add(i) };
                if !at.checked_rem(n).and_then(|at| b.get(at)).map_or(false, |q| same_point(*p, *q)) {
                    all = false;
                    break;
                }
            }
            if all { return Ok(true); }
        }
    }
    Ok(false)
}

pub(super) fn polygons_overlap(a: &[P], b: &[P]) -> Result<bool> {
    if !box_overlap(bounds(a), bounds(b)) { return Ok(false); }
    if any_crossing(a, true, b, true)? { return Ok(true); }
    for (first, other) in [(a.first(), b), (b.first(), a)] {
        if let Some(p) = first {
            if inside(*p, other)? != 0 { return Ok(true); }
        }
    }
    Ok(false)
}

/// The state of one containment test: the outline, and how much work is left.
struct Holder<'a> {
    points: &'a [P],
    work: usize,
}

impl Holder<'_> {
    /// `lseg_inside_poly`: whether the segment from `a` to `b` stays inside,
    /// looking at the sides from `start` on.
    fn segment(&mut self, a: P, b: P, start: usize, depth: u32) -> Result<bool> {
        if depth >= 128 { return Err(complex()); }
        let points = self.points;
        let n = points.len();
        let Some(&before) = points.get(if start == 0 { n.saturating_sub(1) } else { start.saturating_sub(1) }) else {
            return Ok(false);
        };
        let mut from = before;
        let mut inside_all = true;
        let mut crossed = false;
        for (i, &to) in points.iter().enumerate().skip(start) {
            if !inside_all { break; }
            self.work = self.work.checked_sub(1).ok_or_else(complex)?;
            let next = i.saturating_add(1);
            let deeper = depth.saturating_add(1);
            if seg_holds(from, to, a)? {
                if seg_holds(from, to, b)? { return Ok(true); }
                inside_all = self.touched(a, b, (from, to), next, deeper)?;
            } else if seg_holds(from, to, b)? {
                inside_all = self.touched(b, a, (from, to), next, deeper)?;
            } else if let Some(at) = seg_cross((a, b), (from, to))? {
                crossed = true;
                inside_all = self.segment(a, at, next, deeper)?;
                if inside_all { inside_all = self.segment(b, at, next, deeper)?; }
            }
            from = to;
        }
        if inside_all && !crossed {
            inside_all = inside(middle(a, b)?, points)? != 0;
        }
        Ok(inside_all)
    }

    /// The segment from `a`, which is on the side, to `b`, which is not.
    fn touched(&mut self, a: P, b: P, side: (P, P), start: usize, depth: u32) -> Result<bool> {
        if depth >= 128 { return Err(complex()); }
        let (p, q) = side;
        let end = if same_point(a, p) { if seg_holds(a, b, q)? { Some(q) } else { None } }
            else if same_point(a, q) { if seg_holds(a, b, p)? { Some(p) } else { None } }
            else if seg_holds(a, b, p)? { Some(p) }
            else if seg_holds(a, b, q)? { Some(q) }
            else { None };
        match end {
            Some(end) => self.segment(b, end, start, depth.saturating_add(1)),
            None => Ok(true),
        }
    }
}

pub(super) fn polygon_holds(outer: &[P], inner: &[P]) -> Result<bool> {
    let (oh, ol) = bounds(outer);
    let (ih, il) = bounds(inner);
    if !(ge(oh.x, ih.x) && le(ol.x, il.x) && ge(oh.y, ih.y) && le(ol.y, il.y)) { return Ok(false); }
    let mut holder = Holder { points: outer, work: MAX_WORK };
    for (a, b) in edges(inner, true) {
        if !holder.segment(a, b, 0, 0)? { return Ok(false); }
    }
    Ok(true)
}

/// The distance from a point to a polygon, zero inside it.
pub(super) fn point_polygon(p: P, points: &[P]) -> Result<f64> {
    if inside(p, points)? != 0 { return Ok(0.0); }
    Ok(path_point(points, true, p)?.unwrap_or(0.0))
}
