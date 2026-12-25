//! Lines and segments: slopes, intersections and closest points.
use super::*;

fn slope_between(a: P, b: P) -> Result<f64> {
    if eq(a.x, b.x) { return Ok(f64::INFINITY); }
    if eq(a.y, b.y) { return Ok(0.0); }
    div(sub(a.y, b.y)?, sub(a.x, b.x)?)
}

/// The slope of a perpendicular to the line through `a` and `b`.
fn normal_between(a: P, b: P) -> Result<f64> {
    if eq(a.x, b.x) { return Ok(0.0); }
    if eq(a.y, b.y) { return Ok(f64::INFINITY); }
    div(sub(a.x, b.x)?, sub(b.y, a.y)?)
}

pub(super) fn slope(a: P, b: P) -> Result<f64> { slope_between(a, b) }
pub(super) fn normal(a: P, b: P) -> Result<f64> { normal_between(a, b) }

/// The line through `p` with slope `m`.
pub(super) fn sloped(p: P, m: f64) -> Result<Line> {
    Ok(if m.is_infinite() {
        Line { a: -1.0, b: 0.0, c: p.x }
    } else if m == 0.0 {
        Line { a: 0.0, b: -1.0, c: p.y }
    } else {
        let c = sub(p.y, mul(m, p.x)?)?;
        Line { a: m, b: -1.0, c: if c == 0.0 { 0.0 } else { c } }
    })
}

pub(super) fn through(a: P, b: P) -> Result<Line> { sloped(a, slope_between(a, b)?) }

fn steepness(l: Line) -> Result<f64> {
    if zero(l.a) { return Ok(0.0); }
    if zero(l.b) { return Ok(f64::INFINITY); }
    div(l.a, -l.b)
}

fn inverse_steepness(l: Line) -> Result<f64> {
    if zero(l.a) { return Ok(f64::INFINITY); }
    if zero(l.b) { return Ok(0.0); }
    div(l.b, l.a)
}

/// Where two lines cross, or `None` for parallel ones.
pub(super) fn cross(l1: Line, l2: Line) -> Result<Option<P>> {
    let (first, second) = if !zero(l1.b) { (l1, l2) } else if !zero(l2.b) { (l2, l1) } else { return Ok(None); };
    if eq(second.a, mul(first.a, div(second.b, first.b)?)?) { return Ok(None); }
    let x = div(sub(mul(first.b, second.c)?, mul(second.b, first.c)?)?,
        sub(mul(first.a, second.b)?, mul(second.a, first.b)?)?)?;
    let y = div(-add(mul(first.a, x)?, first.c)?, first.b)?;
    Ok(Some(P { x: if x == 0.0 { 0.0 } else { x }, y: if y == 0.0 { 0.0 } else { y } }))
}

pub(super) fn line_holds(l: Line, p: P) -> Result<bool> {
    Ok(zero(add(add(mul(l.a, p.x)?, mul(l.b, p.y)?)?, l.c)?))
}

/// The point of the line closest to `p`, and how far it is.
pub(super) fn line_near(l: Line, p: P) -> Result<(f64, P)> {
    let normal = sloped(p, inverse_steepness(l)?)?;
    let Some(near) = cross(normal, l)? else { return Ok((f64::NAN, p)); };
    Ok((distance(near, p)?, near))
}

pub(super) fn seg_holds(a: P, b: P, p: P) -> Result<bool> {
    Ok(eq(add(distance(p, a)?, distance(p, b)?)?, distance(a, b)?))
}

/// Where the segment crosses the line.
pub(super) fn seg_cross_line(a: P, b: P, l: Line) -> Result<Option<P>> {
    let own = sloped(a, slope_between(a, b)?)?;
    let Some(at) = cross(own, l)? else { return Ok(None); };
    if !seg_holds(a, b, at)? { return Ok(None); }
    Ok(Some(if same_point(at, a) { a } else if same_point(at, b) { b } else { at }))
}

pub(super) fn seg_cross(a: (P, P), b: (P, P)) -> Result<Option<P>> {
    let other = sloped(b.0, slope_between(b.0, b.1)?)?;
    let Some(at) = seg_cross_line(a.0, a.1, other)? else { return Ok(None); };
    if !seg_holds(b.0, b.1, at)? { return Ok(None); }
    Ok(Some(at))
}

/// The point of the segment closest to `p`.
pub(super) fn seg_near(a: P, b: P, p: P) -> Result<(f64, P)> {
    let normal = sloped(p, normal_between(a, b)?)?;
    let (_, near) = seg_near_line(a, b, normal)?;
    Ok((distance(near, p)?, near))
}

/// The point of the segment closest to the line.
pub(super) fn seg_near_line(a: P, b: P, l: Line) -> Result<(f64, P)> {
    if let Some(at) = seg_cross_line(a, b, l)? { return Ok((0.0, at)); }
    let first = line_near(l, a)?.0;
    let second = line_near(l, b)?.0;
    Ok(if first < second { (first, a) } else { (second, b) })
}

/// The point of segment `on` closest to segment `to`.
pub(super) fn seg_near_seg(on: (P, P), to: (P, P)) -> Result<(f64, P)> {
    if let Some(at) = seg_cross(on, to)? { return Ok((0.0, at)); }
    let mut best = seg_near(on.0, on.1, to.0)?;
    let second = seg_near(on.0, on.1, to.1)?;
    if below(second.0, best.0) { best = second; }
    for end in [on.0, on.1] {
        let d = seg_near(to.0, to.1, end)?.0;
        if d < best.0 { best = (d, end); }
    }
    Ok(best)
}

/// The four sides of a box, in the order PostgreSQL tries them.
pub(super) fn sides(h: P, l: P) -> [(P, P); 4] {
    let up = P { x: l.x, y: h.y };
    let down = P { x: h.x, y: l.y };
    [(l, up), (h, up), (l, down), (h, down)]
}

pub(super) fn box_holds(h: P, l: P, p: P) -> bool { h.x >= p.x && l.x <= p.x && h.y >= p.y && l.y <= p.y }

pub(super) fn box_overlap(a: (P, P), b: (P, P)) -> bool {
    le(a.1.x, b.0.x) && le(b.1.x, a.0.x) && le(a.1.y, b.0.y) && le(b.1.y, a.0.y)
}

pub(super) fn box_near(h: P, l: P, p: P) -> Result<(f64, P)> {
    if box_holds(h, l, p) { return Ok((0.0, p)); }
    let mut best: Option<(f64, P)> = None;
    for (a, b) in sides(h, l) {
        let next = seg_near(a, b, p)?;
        if best.map_or(true, |(d, _)| below(next.0, d)) { best = Some(next); }
    }
    Ok(best.unwrap_or((0.0, p)))
}

/// Whether the segment touches the box, and the point of the segment
/// nearest the box's middle if it may.
fn box_meets(h: P, l: P, a: P, b: P) -> Result<Option<P>> {
    let extent = (P { x: high(a.x, b.x), y: high(a.y, b.y) }, P { x: low(a.x, b.x), y: low(a.y, b.y) });
    if !box_overlap(extent, (h, l)) { return Ok(None); }
    let at = seg_near(a, b, middle(h, l)?)?.1;
    if box_holds(h, l, a) || box_holds(h, l, b) { return Ok(Some(at)); }
    for side in sides(h, l) {
        if seg_cross(side, (a, b))?.is_some() { return Ok(Some(at)); }
    }
    Ok(None)
}

pub(super) fn box_meets_seg(h: P, l: P, a: P, b: P) -> Result<bool> { Ok(box_meets(h, l, a, b)?.is_some()) }

/// The point of the box closest to the segment.
pub(super) fn box_near_seg(h: P, l: P, a: P, b: P) -> Result<(f64, P)> {
    if let Some(at) = box_meets(h, l, a, b)? { return Ok((0.0, at)); }
    let mut best: Option<(f64, P)> = None;
    for side in sides(h, l) {
        let next = seg_near_seg(side, (a, b))?;
        if best.map_or(true, |(d, _)| below(next.0, d)) { best = Some(next); }
    }
    Ok(best.unwrap_or((f64::NAN, a)))
}

pub(super) fn box_meets_line(h: P, l: P, line: Line) -> Result<bool> {
    for (a, b) in sides(h, l) {
        if seg_cross_line(a, b, line)?.is_some() { return Ok(true); }
    }
    Ok(false)
}

pub(super) fn perpendicular(a: Line, b: Line) -> Result<bool> {
    if zero(a.a) { return Ok(zero(b.b)); }
    if zero(b.a) { return Ok(zero(a.b)); }
    if zero(a.b) { return Ok(zero(b.a)); }
    if zero(b.b) { return Ok(zero(a.a)); }
    Ok(eq(div(mul(a.a, b.a)?, mul(a.b, b.b)?)?, -1.0))
}

pub(super) fn same_line(a: Line, b: Line) -> Result<bool> {
    if [a.a, a.b, a.c, b.a, b.b, b.c].iter().any(|x| x.is_nan()) {
        let exact = |x: f64, y: f64| x == y || (x.is_nan() && y.is_nan());
        return Ok(exact(a.a, b.a) && exact(a.b, b.b) && exact(a.c, b.c));
    }
    let ratio = if !zero(b.a) { div(a.a, b.a)? }
        else if !zero(b.b) { div(a.b, b.b)? }
        else if !zero(b.c) { div(a.c, b.c)? }
        else { 1.0 };
    Ok(eq(a.a, mul(ratio, b.a)?) && eq(a.b, mul(ratio, b.b)?) && eq(a.c, mul(ratio, b.c)?))
}

pub(super) fn line_distance(a: Line, b: Line) -> Result<f64> {
    if cross(a, b)?.is_some() { return Ok(0.0); }
    let ratio = if !zero(a.a) && !zero(b.a) { div(a.a, b.a)? }
        else if !zero(a.b) && !zero(b.b) { div(a.b, b.b)? }
        else { 1.0 };
    div(sub(a.c, mul(ratio, b.c)?)?.abs(), hypot(a.a, a.b)?)
}
