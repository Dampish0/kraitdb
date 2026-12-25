//! Polymorphic parameters and results: which concrete types a call gives
//! `anyelement`, `anycompatible` and their relatives.
use super::*;
use plpgsql::Routine;
use std::sync::Arc;

const ELEMENT: u32 = 2283;
const ARRAY: u32 = 2277;
const NONARRAY: u32 = 2776;
const ENUM: u32 = 3500;
const RANGE: u32 = 3831;
const MULTIRANGE: u32 = 4537;
const C_ELEMENT: u32 = 5077;
const C_ARRAY: u32 = 5078;
const C_NONARRAY: u32 = 5079;
const C_RANGE: u32 = 5080;
const C_MULTIRANGE: u32 = 4538;

/// Each range type, its multirange and its subtype.
fn ranges() -> [(Type, Type, Type); 6] {
    [
    (Type::Int4Range, Type::Int4Multi, Type::Int4), (Type::Int8Range, Type::Int8Multi, Type::Int8),
    (Type::NumRange, Type::NumMulti, Type::Numeric), (Type::TsRange, Type::TsMulti, Type::Timestamp),
    (Type::TstzRange, Type::TstzMulti, Type::Timestamptz), (Type::DateRange, Type::DateMulti, Type::Date),
    ]
}

fn compatible(poly: u32) -> bool { matches!(poly, C_ELEMENT | C_ARRAY | C_NONARRAY | C_RANGE | C_MULTIRANGE) }

/// What one argument of a variadic polymorphic array stands for.
pub(super) fn item(poly: u32) -> u32 {
    match poly { ARRAY => ELEMENT, C_ARRAY => C_ELEMENT, p => p }
}

pub(super) fn is(f: &Routine) -> bool {
    f.args.iter().map(|a| &a.declared).chain(&f.results).any(|d| d.poly != 0)
}

/// The types that a call's arguments give each family.
#[derive(Default)]
pub(super) struct Solved {
    exact: Option<Type>,
    common: Option<Type>,
    /// The range type of each family, if an argument has one.
    range: Option<usize>,
    common_range: Option<usize>,
}

impl Solved {
    /// The concrete type of a polymorphic parameter or result.
    pub(super) fn concrete(&self, poly: u32) -> Option<Type> {
        let (element, range) = if compatible(poly) { (self.common, self.common_range) } else { (self.exact, self.range) };
        match poly {
            ELEMENT | NONARRAY | ENUM | C_ELEMENT | C_NONARRAY => element,
            ARRAY | C_ARRAY => element.filter(|t| t.element().is_none()).map(Type::array),
            RANGE | C_RANGE => range.and_then(|i| ranges().get(i).copied()).map(|r| r.0),
            MULTIRANGE | C_MULTIRANGE => range.and_then(|i| ranges().get(i).copied()).map(|r| r.1),
            _ => None,
        }
    }
}

/// Solve for the arguments, each a polymorphic type and what is passed for
/// it. `None` if no types can hold them all.
pub(super) fn solve(args: &[(u32, Type)], is_enum: &dyn Fn(Type) -> bool) -> Option<Solved> {
    let mut out = Solved::default();
    let mut candidates = Vec::new();
    for &(poly, ty) in args {
        if ty == Type::Unknown { continue; }
        let mut range = None;
        let element = match poly {
            ARRAY | C_ARRAY => ty.element()?,
            RANGE | C_RANGE => {
                let i = ranges().iter().position(|r| r.0 == ty)?;
                range = Some(i);
                ranges().get(i).copied()?.2
            }
            MULTIRANGE | C_MULTIRANGE => {
                let i = ranges().iter().position(|r| r.1 == ty)?;
                range = Some(i);
                ranges().get(i).copied()?.2
            }
            _ => ty,
        };
        let family = if compatible(poly) { &mut out.common_range } else { &mut out.range };
        if range.is_some() {
            if family.is_some() && *family != range { return None; }
            *family = range;
        }
        if compatible(poly) { candidates.push(element); }
        else if out.exact.map_or(false, |t| t != element) { return None; }
        else { out.exact = Some(element); }
    }
    for t in &candidates {
        out.common = Some(match out.common { None => *t, Some(c) => bind::unify(c, *t)? });
    }
    if let Some(sub) = out.common_range.and_then(|i| ranges().get(i).copied()).map(|r| r.2) {
        if candidates.iter().any(|&t| t != sub && !bind::implicit_cast(t, sub)) { return None; }
        out.common = Some(sub);
    }
    // Strings and NULLs alone are text to the compatible family.
    if out.common.is_none() && args.iter().any(|a| compatible(a.0)) { out.common = Some(Type::Text); }
    for &(poly, _) in args {
        let element = if compatible(poly) { out.common } else { out.exact };
        if matches!(poly, NONARRAY | C_NONARRAY) && element.map_or(false, |t| t.element().is_some()) { return None; }
        if poly == ENUM && element.map_or(false, |t| !is_enum(t)) { return None; }
    }
    Some(out)
}

pub(super) fn undetermined() -> SqlError {
    SqlError::new("42804", "could not determine polymorphic type because input has type unknown".to_string())
}

/// Refuse a polymorphic result that no parameter determines.
pub(super) fn check_results(f: &Routine) -> Result<(), SqlError> {
    let inputs: Vec<u32> = f.args.iter().filter(|a| a.mode != "out").map(|a| a.declared.poly).filter(|&p| p != 0).collect();
    for poly in f.args.iter().filter(|a| a.mode != "in" && a.mode != "variadic").map(|a| a.declared.poly)
        .chain(f.results.iter().map(|d| d.poly)).filter(|&p| p != 0) {
        let range = matches!(poly, RANGE | MULTIRANGE | C_RANGE | C_MULTIRANGE);
        if inputs.iter().any(|&p| compatible(p) == compatible(poly)
            && (!range || matches!(p, RANGE | MULTIRANGE | C_RANGE | C_MULTIRANGE))) { continue; }
        let prefix = if compatible(poly) { "anycompatible" } else { "any" };
        let needed = if range { format!("{0}range or {0}multirange", prefix) }
            else if compatible(poly) { "anycompatible, anycompatiblearray, anycompatiblenonarray, anycompatiblerange, or anycompatiblemultirange".to_string() }
            else { "anyelement, anyarray, anynonarray, anyenum, anyrange, or anymultirange".to_string() };
        return Err(SqlError::new("42P13", "cannot determine result data type".to_string()).with_detail(
            format!("A result of type {} requires at least one input of type {}.", plpgsql::polymorphic_name(poly), needed)));
    }
    Ok(())
}

impl Engine {
    pub(super) fn is_enum(&self, ty: Type) -> bool {
        matches!(ty, Type::Named(id) if matches!(self.objects.types.get(&id).map(|t| &t.kind), Some(named::Data::Enum(_))))
    }

    /// The routine with the types that parameters of these types give it.
    /// `types` follows the parameters that a call passes, and may stop short.
    pub(super) fn instance(&self, f: &Routine, types: &[Type]) -> Result<Routine, SqlError> {
        let passed: Vec<(u32, Type)> = f.args.iter().filter(|a| f.procedure || a.mode != "out").zip(types)
            .filter(|(a, _)| a.declared.poly != 0).map(|(a, t)| (a.declared.poly, *t)).collect();
        let solved = solve(&passed, &|t| self.is_enum(t)).ok_or_else(undetermined)?;
        let concrete = |poly: u32| solved.concrete(poly).ok_or_else(undetermined);
        let mut out = f.clone();
        for a in &mut out.args {
            if a.declared.poly != 0 { a.ty = concrete(a.declared.poly)?; }
        }
        for ((_, ty), d) in out.outputs.iter_mut().zip(&out.results) {
            if d.poly != 0 { *ty = concrete(d.poly)?; }
        }
        Ok(out)
    }

    /// The routine that a bound call runs.
    pub(super) fn called(&self, b: &Bound) -> Result<Arc<Routine>, SqlError> {
        let Kind::User(id, args) = &b.kind else {
            return Err(SqlError::new("0A000", "functions in FROM is not supported yet".to_string()));
        };
        let f = self.objects.functions.get(id).ok_or_else(functions_user::invalid)?;
        if !is(f) { return Ok(f.clone()); }
        Ok(Arc::new(self.instance(f, &args.iter().map(|a| a.ty).collect::<Vec<_>>())?))
    }
}
