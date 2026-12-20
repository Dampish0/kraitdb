//! Float8 overloads. Reduce angles in degrees before converting, including at the poles.
use super::*;

pub const PI: f64 = 3.14159265358979323846264338327950288;
const RAD: f64 = PI / 180.0;

fn domain() -> SqlError { error("22003", "input is out of range") }

fn quadrant(x: f64) -> (f64, f64) {
    let a = x.abs() % 360.0;
    let b = if a > 180.0 { 360.0 - a } else { a };
    let t = if b > 90.0 { 180.0 - b } else { b };
    let (mut s, mut c) = if t == 45.0 {
        let v = (45.0 * RAD).sin();
        (v, v)
    } else {
        let small = t.min(90.0 - t);
        // Normalize with the same libm result at 30 degrees to make sin(30) exactly 1/2.
        let sin = (small * RAD).sin() / (30.0 * RAD).sin() * 0.5;
        let cos = (small * RAD).cos();
        if t < 45.0 { (sin, cos) } else { (cos, sin) }
    };
    if (x < 0.0) != (a > 180.0) { s = -s; }
    if b > 90.0 { c = -c; }
    (s, c)
}

fn asin_deg(x: f64) -> f64 {
    let t = x.abs();
    let v = if t == 0.5 { 30.0 } else if t > 0.5 {
        90.0 - t.acos() / RAD
    } else { t.asin() / RAD };
    if x < 0.0 { -v } else { v }
}

pub fn atan2(y: f64, x: f64, degrees: bool) -> f64 {
    let a = y.atan2(x);
    if degrees { a / 1.0f64.atan() * 45.0 } else { a }
}

pub fn unary(name: &str, x: f64) -> Result<f64> {
    let y = match name {
        "pi" => PI,
        "cbrt" => x.cbrt(),
        "degrees" => x / RAD,
        "radians" => x * RAD,
        "sin" | "cos" | "tan" | "cot" | "sind" | "cosd" | "tand" | "cotd"
            if x.is_infinite() => return Err(domain()),
        "sin" => x.sin(),
        "cos" => x.cos(),
        "tan" => x.tan(),
        "cot" => 1.0 / x.tan(),
        "sind" | "cosd" | "tand" | "cotd" => {
            let (s,c) = quadrant(x);
            match name {
                "sind" => s,
                "cosd" => c,
                "tand" => if s == 0.0 { 0.0 } else { s/c },
                _ => if c == 0.0 { 0.0 } else { c/s },
            }
        }
        "asin" | "acos" | "asind" | "acosd" | "atanh" if x.abs() > 1.0 => return Err(domain()),
        "asin" => x.asin(),
        "acos" => x.acos(),
        "atan" => x.atan(),
        "asind" => asin_deg(x),
        "acosd" => if x > 0.5 { x.acos() / RAD } else { 90.0 - asin_deg(x) },
        "atand" => x.atan() / 1.0f64.atan() * 45.0,
        "sinh" => x.sinh(),
        "cosh" => x.cosh(),
        "tanh" => x.tanh(),
        "asinh" => x.asinh(),
        "acosh" if x < 1.0 => return Err(domain()),
        "acosh" => x.acosh(),
        "atanh" => x.atanh(),
        "ln" | "log" | "log10" if x == 0.0 => return Err(error("2201E", "cannot take logarithm of zero")),
        "ln" | "log" | "log10" if x < 0.0 => return Err(error("2201E", "cannot take logarithm of a negative number")),
        "ln" => x.ln(),
        "log" | "log10" => x.log10(),
        _ => return Err(error("42883", "unknown math function")),
    };
    if matches!(name, "degrees" | "radians") && x.is_finite() {
        if y.is_infinite() { return Err(error("22003", "value out of range: overflow")); }
        if y == 0.0 && x != 0.0 { return Err(error("22003", "value out of range: underflow")); }
    }
    Ok(y)
}
