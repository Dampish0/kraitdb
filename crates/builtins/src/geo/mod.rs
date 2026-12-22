//! The geometric types of PostgreSQL, after `geo_ops.c`: values, the
//! tolerant comparisons and the checked float arithmetic they share.
use super::*;

mod lines;
mod shapes;
mod text;
mod ops;
pub use text::{parse, receive};
pub use ops::{call, subscript, Arg, Out};

/// Coordinates closer than this are the same.
const EPSILON: f64 = 1.0E-6;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct P {
    pub x: f64,
    pub y: f64,
}

/// The line `a*x + b*y + c = 0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub a: f64,
    pub b: f64,
    pub c: f64,
}

/// Which geometric type a value or a column is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Point,
    Lseg,
    Path,
    Box,
    Polygon,
    Line,
    Circle,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Point => "point",
            Kind::Lseg => "lseg",
            Kind::Path => "path",
            Kind::Box => "box",
            Kind::Polygon => "polygon",
            Kind::Line => "line",
            Kind::Circle => "circle",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Geo {
    Point(P),
    Lseg(P, P),
    Path { closed: bool, points: Vec<P> },
    /// The upper right and lower left corners.
    Box(P, P),
    Polygon(Vec<P>),
    Line(Line),
    Circle(P, f64),
}

impl Geo {
    pub fn kind(&self) -> Kind {
        match self {
            Geo::Point(..) => Kind::Point,
            Geo::Lseg(..) => Kind::Lseg,
            Geo::Path { .. } => Kind::Path,
            Geo::Box(..) => Kind::Box,
            Geo::Polygon(..) => Kind::Polygon,
            Geo::Line(..) => Kind::Line,
            Geo::Circle(..) => Kind::Circle,
        }
    }

    /// The bytes a value holds beyond its fixed size.
    pub fn size(&self) -> usize {
        match self {
            Geo::Path { points, .. } | Geo::Polygon(points) => points.len().saturating_mul(16).saturating_add(40),
            Geo::Point(..) => 16,
            Geo::Line(..) | Geo::Circle(..) => 24,
            Geo::Lseg(..) | Geo::Box(..) => 32,
        }
    }
}

fn overflow() -> SqlError { error("22003", "value out of range: overflow") }
fn underflow() -> SqlError { error("22003", "value out of range: underflow") }

fn add(a: f64, b: f64) -> Result<f64> {
    let r = a + b;
    if r.is_infinite() && !a.is_infinite() && !b.is_infinite() { return Err(overflow()); }
    Ok(r)
}

fn sub(a: f64, b: f64) -> Result<f64> { add(a, -b) }

fn mul(a: f64, b: f64) -> Result<f64> {
    let r = a * b;
    if r.is_infinite() && !a.is_infinite() && !b.is_infinite() { return Err(overflow()); }
    if r == 0.0 && a != 0.0 && b != 0.0 { return Err(underflow()); }
    Ok(r)
}

fn div(a: f64, b: f64) -> Result<f64> {
    if b == 0.0 && !a.is_nan() { return Err(error("22012", "division by zero")); }
    let r = a / b;
    if r.is_infinite() && !a.is_infinite() { return Err(overflow()); }
    if r == 0.0 && a != 0.0 && !b.is_infinite() { return Err(underflow()); }
    Ok(r)
}

fn zero(a: f64) -> bool { a.abs() <= EPSILON }
fn eq(a: f64, b: f64) -> bool { a == b || (a - b).abs() <= EPSILON }
fn lt(a: f64, b: f64) -> bool { a + EPSILON < b }
fn le(a: f64, b: f64) -> bool { a <= b + EPSILON }
fn gt(a: f64, b: f64) -> bool { a > b + EPSILON }
fn ge(a: f64, b: f64) -> bool { a + EPSILON >= b }

/// PostgreSQL's order of doubles, in which NaN is the largest.
fn below(a: f64, b: f64) -> bool { !a.is_nan() && (b.is_nan() || a < b) }
fn low(a: f64, b: f64) -> f64 { if below(a, b) { a } else { b } }
fn high(a: f64, b: f64) -> f64 { if below(b, a) { a } else { b } }

/// `sqrt(x*x + y*y)` without needless overflow, as `pg_hypot` computes it.
fn hypot(x: f64, y: f64) -> Result<f64> {
    if x.is_infinite() || y.is_infinite() { return Ok(f64::INFINITY); }
    if x.is_nan() || y.is_nan() { return Ok(f64::NAN); }
    let (mut x, mut y) = (x.abs(), y.abs());
    if x < y { std::mem::swap(&mut x, &mut y); }
    if y == 0.0 { return Ok(x); }
    let ratio = y / x;
    let r = x * (1.0 + ratio * ratio).sqrt();
    if r.is_infinite() { return Err(overflow()); }
    if r == 0.0 { return Err(underflow()); }
    Ok(r)
}

fn distance(a: P, b: P) -> Result<f64> { hypot(sub(a.x, b.x)?, sub(a.y, b.y)?) }

fn same_point(a: P, b: P) -> bool {
    if a.x.is_nan() || a.y.is_nan() || b.x.is_nan() || b.y.is_nan() {
        let exact = |x: f64, y: f64| x == y || (x.is_nan() && y.is_nan());
        return exact(a.x, b.x) && exact(a.y, b.y);
    }
    eq(a.x, b.x) && eq(a.y, b.y)
}

fn point_add(a: P, b: P) -> Result<P> { Ok(P { x: add(a.x, b.x)?, y: add(a.y, b.y)? }) }
fn point_sub(a: P, b: P) -> Result<P> { Ok(P { x: sub(a.x, b.x)?, y: sub(a.y, b.y)? }) }

/// Points multiply and divide as complex numbers.
fn point_mul(a: P, b: P) -> Result<P> {
    Ok(P { x: sub(mul(a.x, b.x)?, mul(a.y, b.y)?)?, y: add(mul(a.x, b.y)?, mul(a.y, b.x)?)? })
}

fn point_div(a: P, b: P) -> Result<P> {
    let size = add(mul(b.x, b.x)?, mul(b.y, b.y)?)?;
    Ok(P {
        x: div(add(mul(a.x, b.x)?, mul(a.y, b.y)?)?, size)?,
        y: div(sub(mul(a.y, b.x)?, mul(a.x, b.y)?)?, size)?,
    })
}

fn middle(a: P, b: P) -> Result<P> { Ok(P { x: div(add(a.x, b.x)?, 2.0)?, y: div(add(a.y, b.y)?, 2.0)? }) }

/// The box with these two opposite corners.
fn boxed(a: P, b: P) -> Geo {
    Geo::Box(P { x: high(a.x, b.x), y: high(a.y, b.y) }, P { x: low(a.x, b.x), y: low(a.y, b.y) })
}

/// The corners of the smallest box holding `points`.
fn bounds(points: &[P]) -> (P, P) {
    let first = points.first().copied().unwrap_or_default();
    points.iter().fold((first, first), |(h, l), p| (
        P { x: high(h.x, p.x), y: high(h.y, p.y) },
        P { x: low(l.x, p.x), y: low(l.y, p.y) }))
}
