//! The built-in rows of `pg_cast`, `pg_operator` and `pg_conversion`.
use super::*;
use Value::{Bool as B, Int4 as I};

/// The two conversions that the server can do, as `pg_conversion` lists them:
/// OID, name, source and target encoding.
const CONVERSIONS: [(u32, &str, i32, i32); 2] =
    [(4518, "iso_8859_1_to_utf8", 8, 6), (4519, "utf8_to_iso_8859_1", 6, 8)];

fn number(field: &str) -> u32 {
    field.parse().unwrap_or(0)
}

pub(super) fn casts(rows: &mut system::Rows) {
    for line in builtin_objects::casts() {
        if let [oid, source, target, function, context, method] = line.split('|').collect::<Vec<_>>().as_slice() {
            rows.push(&[("oid", system::id(number(oid))), ("castsource", system::id(number(source))),
                ("casttarget", system::id(number(target))), ("castfunc", system::id(number(function))),
                ("castcontext", system::text(context)), ("castmethod", system::text(method))]);
        }
    }
}

pub(super) fn operators(rows: &mut system::Rows) {
    for line in builtin_objects::operators() {
        if let [oid, name, kind, merges, hashes, left, right, result, com, neg, code, rest, join] =
            line.split(' ').collect::<Vec<_>>().as_slice()
        {
            rows.push(&[("oid", system::id(number(oid))), ("oprname", system::text(name)),
                ("oprnamespace", system::id(11)), ("oprowner", system::id(10)), ("oprkind", system::text(kind)),
                ("oprcanmerge", B(*merges == "t")), ("oprcanhash", B(*hashes == "t")),
                ("oprleft", system::id(number(left))), ("oprright", system::id(number(right))),
                ("oprresult", system::id(number(result))), ("oprcom", system::id(number(com))),
                ("oprnegate", system::id(number(neg))), ("oprcode", system::id(number(code))),
                ("oprrest", system::id(number(rest))), ("oprjoin", system::id(number(join)))]);
        }
    }
}

/// Whether `pg_operator` has a built-in row of this OID.
pub(super) fn has_operator(oid: u32) -> bool {
    let prefix = format!("{} ", oid);
    builtin_objects::operators().any(|line| line.starts_with(&prefix))
}

/// Whether a built-in operator has this name and these operand types.
pub(super) fn operator_named(name: &str, left: u32, right: u32) -> bool {
    builtin_objects::operators().any(|line| {
        let mut parts = line.split(' ').skip(1);
        parts.next() == Some(name) && parts.nth(3).map(number) == Some(left) && parts.next().map(number) == Some(right)
    })
}

pub(super) fn conversions(rows: &mut system::Rows) {
    for (oid, name, source, target) in CONVERSIONS {
        rows.push(&[("oid", system::id(oid)), ("conname", system::text(name)), ("connamespace", system::id(11)),
            ("conowner", system::id(10)), ("conforencoding", I(source)), ("contoencoding", I(target)),
            ("conproc", system::id(0)), ("condefault", B(true))]);
    }
}

pub(super) fn has_conversion(oid: u32) -> bool {
    CONVERSIONS.iter().any(|c| c.0 == oid)
}
