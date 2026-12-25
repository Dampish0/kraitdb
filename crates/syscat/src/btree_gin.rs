//! The btree_gin extension's operator classes: GIN over ordinary scalar
//! values. rattleDB keeps one entry per value, so the classes differ only in
//! their type; this table is where they are registered.
//!
//! PostgreSQL assigns the OIDs when the extension is created; rattleDB has
//! fixed ones, a block of seven per class from 15600: the family, the class
//! and the pg_amop rows of `<`, `<=`, `=`, `>=` and `>`. `name`, `oid` and
//! `"char"` came later, in blocks of six from 16200 (the last pg_amop OID of
//! one is the next one's family, in another catalog). Append only.
use crate::methods::Class;

const FIRST: u32 = 15600;
const BLOCK: u32 = 7;

/// Input type, class name and the operators by strategy.
const CLASSES: &str = "\
1560|bit_ops|1786|1788|1784|1789|1787
16|bool_ops|58|1694|91|1695|59
1042|bpchar_ops|1058|1059|1054|1061|1060
17|bytea_ops|1957|1958|1955|1960|1959
650|cidr_ops|1203|1204|1201|1206|1205
1082|date_ops|1095|1096|1093|1098|1097
3500|enum_ops|3518|3520|3516|3521|3519
700|float4_ops|622|624|620|625|623
701|float8_ops|672|673|670|675|674
869|inet_ops|1203|1204|1201|1206|1205
21|int2_ops|95|522|94|524|520
23|int4_ops|97|523|96|525|521
20|int8_ops|412|414|410|415|413
1186|interval_ops|1332|1333|1330|1335|1334
774|macaddr8_ops|3364|3365|3362|3367|3366
829|macaddr_ops|1222|1223|1220|1225|1224
790|money_ops|902|904|900|905|903
1700|numeric_ops|1754|1755|1752|1757|1756
25|text_ops|664|665|98|667|666
1083|time_ops|1110|1111|1108|1113|1112
1114|timestamp_ops|2062|2063|2060|2065|2064
1184|timestamptz_ops|1322|1323|1320|1325|1324
1266|timetz_ops|1552|1553|1550|1555|1554
2950|uuid_ops|2974|2976|2972|2977|2975
1562|varbit_ops|1806|1808|1804|1809|1807
1043|varchar_ops|664|665|98|667|666";

/// The later classes, as [`CLASSES`]. rattleDB has no `"char"` columns, so
/// `char_ops` is only listed.
const LATER: &str = "\
19|name_ops|660|661|93|663|662
26|oid_ops|609|611|607|612|610
18|char_ops|631|632|92|634|633";

/// (block, input type, name, operators) of each class.
fn rows() -> impl Iterator<Item = (u32, u32, &'static str, [u32; 5])> {
    let first = CLASSES.lines().zip(0u32..).map(|(line, n)| (line, FIRST.saturating_add(n.saturating_mul(BLOCK))));
    let later = LATER.lines().zip(0u32..).map(|(line, n)| (line, 16200u32.saturating_add(n.saturating_mul(6))));
    first.chain(later).filter_map(|(line, family)| {
        let mut fields = line.split('|');
        let intype = fields.next()?.parse().ok()?;
        let name = fields.next()?;
        let mut operators = [0; 5];
        for o in &mut operators { *o = fields.next()?.parse().ok()?; }
        Some((family, intype, name, operators))
    })
}

pub(crate) fn classes() -> impl Iterator<Item = Class> {
    rows().map(|(family, intype, name, _)| Class { oid: family.saturating_add(1), method: 2742, name, family, intype,
        default: true, keytype: 0 })
}

pub(crate) fn is_class(oid: u32) -> bool { classes().any(|c| c.oid == oid) }

/// The pg_amop rows: (oid, family, type, strategy, operator).
pub(crate) fn operators() -> impl Iterator<Item = (u32, u32, u32, i32, u32)> {
    rows().flat_map(|(family, intype, _, operators)| {
        // PostgreSQL's cidr and varchar classes list the operators of inet and text.
        let ty = match intype { 650 => 869, 1043 => 25, other => other };
        operators.into_iter().zip(1i32..).map(move |(operator, strategy)|
            (family.saturating_add(1).saturating_add(strategy.unsigned_abs()), family, ty, strategy, operator))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oids() {
        assert!(classes().count() == 29);
        assert!(classes().map(|c| c.oid).next() == Some(15601));
        assert!(operators().map(|o| o.0).max() == Some(16218));
    }
}
