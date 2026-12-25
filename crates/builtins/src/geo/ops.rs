//! The operators and functions of the geometric types, by name.
use super::*;
use super::lines::*;
use super::shapes::*;

/// An argument of an operator or function.
#[derive(Clone, Copy)]
pub enum Arg<'a> {
    Shape(&'a Geo),
    Float(f64),
    Int(i64),
}

pub enum Out {
    Null,
    Bool(bool),
    Float(f64),
    Int(i64),
    Shape(Geo),
}

fn unknown() -> SqlError { error("42883", "no matching function signature") }

fn flag(b: bool) -> Result<Out> { Ok(Out::Bool(b)) }
fn number(x: f64) -> Result<Out> { Ok(Out::Float(x)) }
fn shape(g: Geo) -> Result<Out> { Ok(Out::Shape(g)) }
fn point(p: P) -> Result<Out> { Ok(Out::Shape(Geo::Point(p))) }
fn maybe(p: Option<P>) -> Result<Out> { Ok(p.map_or(Out::Null, |p| Out::Shape(Geo::Point(p)))) }

/// `p[0]`, `lseg[1]`, `line[2]`: null past the end.
pub fn subscript(g: &Geo, i: i64) -> Out {
    match (g, i) {
        (Geo::Point(p), 0) => Out::Float(p.x),
        (Geo::Point(p), 1) => Out::Float(p.y),
        (Geo::Lseg(a, _) | Geo::Box(a, _), 0) => Out::Shape(Geo::Point(*a)),
        (Geo::Lseg(_, b) | Geo::Box(_, b), 1) => Out::Shape(Geo::Point(*b)),
        (Geo::Line(l), 0) => Out::Float(l.a),
        (Geo::Line(l), 1) => Out::Float(l.b),
        (Geo::Line(l), 2) => Out::Float(l.c),
        _ => Out::Null,
    }
}

/// An operator, named by its symbol, or a function, by its name.
pub fn call(name: &str, args: &[Arg]) -> Result<Out> {
    match args {
        [Arg::Shape(a)] => unary(name, a),
        [Arg::Shape(a), Arg::Shape(b)] => binary(name, a, b),
        [Arg::Float(x), Arg::Float(y)] if name == "point" => point(P { x: *x, y: *y }),
        [Arg::Shape(Geo::Point(c)), Arg::Float(r)] if name == "circle" => shape(Geo::Circle(*c, *r)),
        [Arg::Int(n), Arg::Shape(Geo::Circle(c, r))] if name == "polygon" => shape(circle_polygon(*n, *c, *r)?),
        _ => Err(unknown()),
    }
}

fn unary(name: &str, a: &Geo) -> Result<Out> {
    use Geo::*;
    match (name, a) {
        ("#" | "npoints", Path { points, .. } | Polygon(points)) => Ok(Out::Int(points.len() as i64)),
        ("@@" | "point" | "center", Lseg(a, b)) => point(middle(*a, *b)?),
        ("@@" | "point" | "center", Box(h, l)) => point(middle(*h, *l)?),
        ("@@" | "point" | "center", Polygon(p)) => point(center(p)?),
        ("@@" | "point" | "center", Circle(c, _)) => point(*c),
        ("@-@" | "length", Lseg(a, b)) => number(distance(*a, *b)?),
        ("@-@" | "length", Path { closed, points }) => number(length(points, *closed)?),
        ("?-", Lseg(a, b)) | ("ishorizontal", Lseg(a, b)) => flag(eq(a.y, b.y)),
        ("?|", Lseg(a, b)) | ("isvertical", Lseg(a, b)) => flag(eq(a.x, b.x)),
        ("?-" | "ishorizontal", Line(l)) => flag(zero(l.a)),
        ("?|" | "isvertical", Line(l)) => flag(zero(l.b)),
        ("area", Box(h, l)) => number(box_area(*h, *l)?),
        ("area", Circle(_, r)) => number(circle_area(*r)?),
        ("area", Path { closed: true, points }) => number(area(points)?),
        ("area", Path { closed: false, .. }) => Ok(Out::Null),
        ("width", Box(h, l)) => number(sub(h.x, l.x)?),
        ("height", Box(h, l)) => number(sub(h.y, l.y)?),
        ("diagonal" | "lseg", Box(h, l)) => shape(Lseg(*h, *l)),
        ("diameter", Circle(_, r)) => number(mul(2.0, *r)?),
        ("radius", Circle(_, r)) => number(*r),
        ("isclosed", Path { closed, .. }) => flag(*closed),
        ("isopen", Path { closed, .. }) => flag(!*closed),
        ("pclose", Path { points, .. }) => shape(Path { closed: true, points: points.clone() }),
        ("popen", Path { points, .. }) => shape(Path { closed: false, points: points.clone() }),
        ("box", Point(p)) => shape(Box(*p, *p)),
        ("box", Polygon(p)) => { let (h, l) = bounds(p); shape(Box(h, l)) }
        ("box", Circle(c, r)) => {
            let d = div(*r, 2.0f64.sqrt())?;
            let delta = P { x: d, y: d };
            shape(boxed(point_add(*c, delta)?, point_sub(*c, delta)?))
        }
        ("circle", Box(h, l)) => {
            let c = middle(*h, *l)?;
            shape(Circle(c, distance(c, *h)?))
        }
        ("circle", Polygon(p)) => shape(around(p)?),
        ("polygon", Box(h, l)) => shape(Polygon(vec![*l, P { x: l.x, y: h.y }, *h, P { x: h.x, y: l.y }])),
        ("polygon", Circle(c, r)) => shape(circle_polygon(12, *c, *r)?),
        ("polygon", Path { closed: true, points }) => shape(Polygon(points.clone())),
        ("polygon", Path { closed: false, .. }) => Err(error("22023", "open path cannot be converted to polygon")),
        ("path", Polygon(p)) => shape(Path { closed: true, points: p.clone() }),
        _ => Err(unknown()),
    }
}

fn box_area(h: P, l: P) -> Result<f64> { mul(sub(h.x, l.x)?, sub(h.y, l.y)?) }
fn circle_area(r: f64) -> Result<f64> { mul(mul(r, r)?, std::f64::consts::PI) }

/// The comparison operators, which order by a size.
fn sized(name: &str, a: f64, b: f64) -> Result<Out> {
    flag(match name {
        "=" => eq(a, b),
        "<>" => !eq(a, b),
        "<" => lt(a, b),
        "<=" => le(a, b),
        ">" => gt(a, b),
        ">=" => ge(a, b),
        _ => return Err(unknown()),
    })
}

fn comparison(name: &str) -> bool { matches!(name, "=" | "<>" | "<" | "<=" | ">" | ">=") }

/// The placement operators over two bounding boxes. Boxes and circles
/// compare within the tolerance, polygons exactly.
fn placed(name: &str, a: (P, P), b: (P, P), exact: bool) -> Option<bool> {
    let less = |x: f64, y: f64| if exact { x < y } else { lt(x, y) };
    let most = |x: f64, y: f64| if exact { x <= y } else { le(x, y) };
    Some(match name {
        "<<" => less(a.0.x, b.1.x),
        "&<" => most(a.0.x, b.0.x),
        ">>" => less(b.0.x, a.1.x),
        "&>" => most(b.1.x, a.1.x),
        "<<|" => less(a.0.y, b.1.y),
        "&<|" => most(a.0.y, b.0.y),
        "|>>" => less(b.0.y, a.1.y),
        "|&>" => most(b.1.y, a.1.y),
        _ => return None,
    })
}

fn circles(name: &str, c: P, r: f64, d: P, s: f64) -> Result<Out> {
    if comparison(name) { return sized(name, circle_area(r)?, circle_area(s)?); }
    flag(match name {
        "~=" => ((r.is_nan() && s.is_nan()) || eq(r, s)) && same_point(c, d),
        "&&" => le(distance(c, d)?, add(r, s)?),
        "<<" => lt(add(c.x, r)?, sub(d.x, s)?),
        ">>" => gt(sub(c.x, r)?, add(d.x, s)?),
        "&<" => le(add(c.x, r)?, add(d.x, s)?),
        "&>" => ge(sub(c.x, r)?, sub(d.x, s)?),
        "<<|" => lt(add(c.y, r)?, sub(d.y, s)?),
        "|>>" => gt(sub(c.y, r)?, add(d.y, s)?),
        "&<|" => le(add(c.y, r)?, add(d.y, s)?),
        "|&>" => ge(sub(c.y, r)?, sub(d.y, s)?),
        "<@" => le(distance(c, d)?, sub(s, r)?),
        "@>" => le(distance(c, d)?, sub(r, s)?),
        "<->" => {
            let gap = sub(distance(c, d)?, add(r, s)?)?;
            return number(if gap < 0.0 { 0.0 } else { gap });
        }
        _ => return Err(unknown()),
    })
}

fn binary(name: &str, a: &Geo, b: &Geo) -> Result<Out> {
    use Geo::*;
    // Each distance is written once, one way round.
    if name == "<->" {
        let swap = matches!((a, b), (Lseg(..) | Path { .. } | Box(..) | Polygon(..) | Line(..) | Circle(..), Point(..))
            | (Box(..), Lseg(..)) | (Line(..), Lseg(..)) | (Circle(..), Polygon(..)));
        let (a, b) = if swap { (b, a) } else { (a, b) };
        return between(a, b);
    }
    match (a, b) {
        (Point(p), Point(q)) => match name {
            "+" => point(point_add(*p, *q)?),
            "-" => point(point_sub(*p, *q)?),
            "*" => point(point_mul(*p, *q)?),
            "/" => point(point_div(*p, *q)?),
            "~=" => flag(same_point(*p, *q)),
            "<>" => flag(!same_point(*p, *q)),
            "<<" => flag(lt(p.x, q.x)),
            ">>" => flag(gt(p.x, q.x)),
            "|>>" | ">^" => flag(gt(p.y, q.y)),
            "<<|" | "<^" => flag(lt(p.y, q.y)),
            "?|" | "isvertical" => flag(eq(p.x, q.x)),
            "?-" | "ishorizontal" => flag(eq(p.y, q.y)),
            "slope" => number(slope(*p, *q)?),
            "lseg" => shape(Lseg(*p, *q)),
            "box" => shape(boxed(*p, *q)),
            "line" => {
                if same_point(*p, *q) {
                    return Err(error("22023", "invalid line specification: must be two distinct points"));
                }
                shape(Line(through(*p, *q)?))
            }
            _ => Err(unknown()),
        },
        (Path { closed, points }, Point(p)) => match name {
            "@>" => flag(on_path(*p, *closed, points)?),
            _ => {
                let mut out = Vec::new();
                for q in points { out.push(moved(name, *q, *p)?); }
                shape(Path { closed: *closed, points: out })
            }
        },
        (Box(h, l), Point(p)) => match name {
            "@>" => flag(box_holds(*h, *l, *p)),
            "+" | "-" => shape(Box(moved(name, *h, *p)?, moved(name, *l, *p)?)),
            _ => shape(boxed(moved(name, *h, *p)?, moved(name, *l, *p)?)),
        },
        (Circle(c, r), Point(p)) => match name {
            "@>" => flag(distance(*c, *p)? <= *r),
            "+" | "-" => shape(Circle(moved(name, *c, *p)?, *r)),
            "*" => shape(Circle(point_mul(*c, *p)?, mul(*r, hypot(p.x, p.y)?)?)),
            "/" => shape(Circle(point_div(*c, *p)?, div(*r, hypot(p.x, p.y)?)?)),
            _ => Err(unknown()),
        },
        (Point(p), Lseg(c, d)) => match name {
            "<@" => flag(seg_holds(*c, *d, *p)?),
            "##" => point(seg_near(*c, *d, *p)?.1),
            _ => Err(unknown()),
        },
        (Point(p), Box(h, l)) => match name {
            "<@" => flag(box_holds(*h, *l, *p)),
            "##" => point(box_near(*h, *l, *p)?.1),
            _ => Err(unknown()),
        },
        (Point(p), Line(line)) => match name {
            "<@" => flag(line_holds(*line, *p)?),
            "##" => point(line_near(*line, *p)?.1),
            _ => Err(unknown()),
        },
        (Point(p), Path { closed, points }) if name == "<@" => flag(on_path(*p, *closed, points)?),
        (Point(p), Polygon(q)) if name == "<@" => flag(inside(*p, q)? != 0),
        (Polygon(q), Point(p)) if name == "@>" => flag(inside(*p, q)? != 0),
        (Point(p), Circle(c, r)) if name == "<@" => flag(distance(*p, *c)? <= *r),
        (Lseg(a, b), Lseg(c, d)) => match name {
            "=" => flag(same_point(*a, *c) && same_point(*b, *d)),
            "<>" => flag(!(same_point(*a, *c) && same_point(*b, *d))),
            "?#" => flag(seg_cross((*a, *b), (*c, *d))?.is_some()),
            "#" => maybe(seg_cross((*a, *b), (*c, *d))?),
            "##" => {
                if slope(*a, *b)? == slope(*c, *d)? { return Ok(Out::Null); }
                point(seg_near_seg((*c, *d), (*a, *b))?.1)
            }
            "?||" | "isparallel" => flag(eq(slope(*a, *b)?, slope(*c, *d)?)),
            "?-|" | "isperp" => flag(eq(slope(*a, *b)?, normal(*c, *d)?)),
            _ => sized(name, distance(*a, *b)?, distance(*c, *d)?),
        },
        (Lseg(a, b), Box(h, l)) => match name {
            "<@" => flag(box_holds(*h, *l, *a) && box_holds(*h, *l, *b)),
            "?#" => flag(box_meets_seg(*h, *l, *a, *b)?),
            "##" => point(box_near_seg(*h, *l, *a, *b)?.1),
            _ => Err(unknown()),
        },
        (Lseg(a, b), Line(line)) => match name {
            "<@" => flag(line_holds(*line, *a)? && line_holds(*line, *b)?),
            "?#" => flag(seg_cross_line(*a, *b, *line)?.is_some()),
            _ => Err(unknown()),
        },
        (Line(line), Lseg(a, b)) if name == "##" => {
            let steep = if zero(line.a) { 0.0 } else if zero(line.b) { f64::INFINITY } else { div(line.a, -line.b)? };
            if slope(*a, *b)? == steep { return Ok(Out::Null); }
            point(seg_near_line(*a, *b, *line)?.1)
        }
        (Line(line), Box(h, l)) if name == "?#" => flag(box_meets_line(*h, *l, *line)?),
        (Line(p), Line(q)) => match name {
            "=" => flag(same_line(*p, *q)?),
            "?#" => flag(cross(*p, *q)?.is_some()),
            "#" => maybe(cross(*p, *q)?),
            "?||" | "isparallel" => flag(cross(*p, *q)?.is_none()),
            "?-|" | "isperp" => flag(perpendicular(*p, *q)?),
            _ => Err(unknown()),
        },
        (Path { closed, points }, Path { closed: other, points: more }) => match name {
            "?#" => flag(path_meets(points, *closed, more, *other)?),
            "+" => {
                if *closed || *other { return Ok(Out::Null); }
                let mut out = points.clone();
                out.extend_from_slice(more);
                shape(Path { closed: false, points: out })
            }
            _ => sized(name, points.len() as f64, more.len() as f64),
        },
        (Box(h, l), Box(j, m)) => {
            let (a, b) = ((*h, *l), (*j, *m));
            if comparison(name) { return sized(name, box_area(*h, *l)?, box_area(*j, *m)?); }
            if let Some(found) = placed(name, a, b, false) { return flag(found); }
            let within = |a: (P, P), b: (P, P)| le(a.0.x, b.0.x) && ge(a.1.x, b.1.x) && le(a.0.y, b.0.y) && ge(a.1.y, b.1.y);
            match name {
                "&&" | "?#" => flag(box_overlap(a, b)),
                "<@" => flag(within(a, b)),
                "@>" => flag(within(b, a)),
                "~=" => flag(same_point(*h, *j) && same_point(*l, *m)),
                "<^" => flag(le(h.y, m.y)),
                ">^" => flag(ge(l.y, j.y)),
                "#" => {
                    if !box_overlap(a, b) { return Ok(Out::Null); }
                    shape(Box(P { x: low(h.x, j.x), y: low(h.y, j.y) }, P { x: high(l.x, m.x), y: high(l.y, m.y) }))
                }
                "bound_box" => shape(Box(P { x: high(h.x, j.x), y: high(h.y, j.y) },
                    P { x: low(l.x, m.x), y: low(l.y, m.y) })),
                _ => Err(unknown()),
            }
        }
        (Polygon(p), Polygon(q)) => {
            if let Some(found) = placed(name, bounds(p), bounds(q), true) { return flag(found); }
            match name {
                "&&" => flag(polygons_overlap(p, q)?),
                "<@" => flag(polygon_holds(q, p)?),
                "@>" => flag(polygon_holds(p, q)?),
                "~=" => flag(same_polygon(p, q)?),
                _ => Err(unknown()),
            }
        }
        (Circle(c, r), Circle(d, s)) => circles(name, *c, *r, *d, *s),
        _ => Err(unknown()),
    }
}

/// The point that `+ - * /` with a point moves `q` to.
fn moved(name: &str, q: P, by: P) -> Result<P> {
    match name {
        "+" => point_add(q, by),
        "-" => point_sub(q, by),
        "*" => point_mul(q, by),
        "/" => point_div(q, by),
        _ => Err(unknown()),
    }
}

fn between(a: &Geo, b: &Geo) -> Result<Out> {
    use Geo::*;
    let measured = |d: Option<f64>| Ok(d.map_or(Out::Null, Out::Float));
    match (a, b) {
        (Point(p), Point(q)) => number(distance(*p, *q)?),
        (Point(p), Lseg(a, b)) => number(seg_near(*a, *b, *p)?.0),
        (Point(p), Path { closed, points }) => measured(path_point(points, *closed, *p)?),
        (Point(p), Box(h, l)) => number(box_near(*h, *l, *p)?.0),
        (Point(p), Polygon(q)) => number(point_polygon(*p, q)?),
        (Point(p), Line(line)) => number(line_near(*line, *p)?.0),
        (Point(p), Circle(c, r)) | (Circle(c, r), Point(p)) => {
            let d = sub(distance(*p, *c)?, *r)?;
            number(if d < 0.0 { 0.0 } else { d })
        }
        (Lseg(a, b), Lseg(c, d)) => number(seg_near_seg((*a, *b), (*c, *d))?.0),
        (Lseg(a, b), Box(h, l)) => number(box_near_seg(*h, *l, *a, *b)?.0),
        (Lseg(a, b), Line(line)) => number(seg_near_line(*a, *b, *line)?.0),
        (Path { closed, points }, Path { closed: other, points: more }) =>
            measured(path_path(points, *closed, more, *other)?),
        (Box(h, l), Box(j, m)) => number(distance(middle(*h, *l)?, middle(*j, *m)?)?),
        (Line(p), Line(q)) => number(line_distance(*p, *q)?),
        (Polygon(p), Polygon(q)) => {
            if polygons_overlap(p, q)? { return number(0.0); }
            measured(path_path(p, true, q, true)?)
        }
        (Polygon(p), Circle(c, r)) => {
            let d = sub(point_polygon(*c, p)?, *r)?;
            number(if d < 0.0 { 0.0 } else { d })
        }
        (Circle(c, r), Circle(d, s)) => circles("<->", *c, *r, *d, *s),
        _ => Err(unknown()),
    }
}
