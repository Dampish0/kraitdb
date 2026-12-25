//! PostgreSQL's ANALYZE algorithms (`compute_scalar_stats`, `compute_array_stats`)
//! over an in-memory sample. Everything here is pure: the caller gathers the
//! sample, and stores the result.
//!
//! The arithmetic follows PostgreSQL 17's analyze.c and array_typanalyze.c step
//! by step so that a table smaller than the sample gives identical rows.
use crate::{ColumnStat, Slot};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use types::{compare, format_text, SqlError, Type, Value};

/// Values wider than this (detoasted, with a 4-byte header) are counted for
/// width but left out of the distinct, MCV and histogram statistics.
const WIDTH_THRESHOLD: usize = 1024;
/// Array values larger than this are skipped by the element statistics.
const ARRAY_WIDTH_THRESHOLD: usize = 0x10000;

fn order(a: &Value, b: &Value) -> Ordering {
    compare(a, b).ok().flatten().unwrap_or(Ordering::Equal)
}

fn varlena(payload: usize) -> usize {
    if payload <= 126 { payload.saturating_add(1) } else { payload.saturating_add(4) }
}

/// Element alignment in bytes (`typalign`).
fn align_of(ty: Type) -> usize {
    match ty {
        Type::Bool | Type::Uuid => 1,
        Type::Int2 => 2,
        Type::Int8 | Type::Float8 | Type::Time | Type::Timestamp | Type::Timestamptz | Type::Interval | Type::Timetz => 8,
        _ => 4,
    }
}

fn round_up(n: usize, a: usize) -> usize {
    if a <= 1 { n } else { n.saturating_add(a - 1) / a * a }
}

/// Size of a value inside an array body, as PostgreSQL stores it (4-byte varlena headers).
fn element_size(ty: Type, v: &Value) -> usize {
    let fixed = ty.size();
    if fixed > 0 { return usize::try_from(fixed).unwrap_or(0); }
    match v {
        Value::Number(n) => 4 + 2 + if n.is_finite() { 2 * n.digit_count() } else { 0 },
        _ => stored_width(ty, v).saturating_sub(1).saturating_add(4).max(4),
    }
}

/// Bytes PostgreSQL's `VARSIZE_ANY` (or the type length) reports for a stored datum.
pub fn stored_width(ty: Type, v: &Value) -> usize {
    match v {
        Value::Null => 0,
        Value::Text(s) | Value::Bpchar(s) | Value::Citext(s) | Value::Xml(s) => varlena(s.len()),
        Value::Bytea(b) => varlena(b.len()),
        Value::Ltree(p) => varlena(p.as_str().len()),
        Value::Hstore(h) => varlena(h.size().saturating_add(h.len().saturating_mul(8)).saturating_add(4)),
        Value::Bit(b) | Value::Varbit(b) => varlena(b.bytes().len().saturating_add(4)),
        Value::Number(n) => if n.is_finite() { varlena(2 + 2 * n.digit_count()) } else { varlena(2) },
        Value::Json(j) => varlena(j.as_str().len()),
        Value::Jsonb(_) | Value::JsonPath(_) | Value::Range(..) | Value::Record(..) =>
            varlena(format_text(v).map_or(0, |s| s.len())),
        Value::Inet(_) | Value::Cidr(_) => varlena(if format_text(v).map_or(false, |s| s.contains(':')) { 18 } else { 6 }),
        Value::Enum(..) => 4,
        Value::Array(e, a) => {
            let nd = a.shape().len();
            let nulls = a.unnest().any(|x| x.is_none());
            let items = a.unnest().count();
            let mut head = 16usize.saturating_add(8usize.saturating_mul(nd));
            if nulls { head = head.saturating_add(items.saturating_add(7) / 8); }
            let mut total = round_up(head, 8);
            let al = align_of(*e);
            for x in a.unnest().flatten() {
                total = total.saturating_add(round_up(element_size(*e, x), al));
            }
            if total <= 130 { total - 3 } else { total }
        }
        _ => {
            let n = ty.size();
            if n > 0 { usize::try_from(n).unwrap_or(0) } else { 8 }
        }
    }
}

fn is_variable(ty: Type) -> bool { ty.size() < 0 }

/// The detoasted size compared with `WIDTH_THRESHOLD`: header plus payload.
fn raw_size(ty: Type, v: &Value) -> usize {
    let w = stored_width(ty, v);
    if w <= 127 && is_variable(ty) { w.saturating_add(3) } else { w }
}

pub struct Params {
    pub ty: Type,
    /// Statistics target of the column.
    pub target: usize,
    pub totalrows: f64,
    pub eq: u32,
    pub lt: u32,
    pub coll: u32,
}

struct Track { count: usize, first: usize }

/// Whole-value statistics shared by scalars and arrays.
fn scalar(p: &Params, sample: &[Value]) -> Result<ColumnStat, SqlError> {
    let samplerows = sample.len();
    let mut null_cnt = 0usize;
    let mut nonnull_cnt = 0usize;
    let mut toowide_cnt = 0usize;
    let mut total_width = 0usize;
    let mut values: Vec<(&Value, usize)> = Vec::new();
    for v in sample {
        if v.is_null() { null_cnt += 1; continue; }
        nonnull_cnt += 1;
        total_width = total_width.saturating_add(stored_width(p.ty, v));
        if is_variable(p.ty) && raw_size(p.ty, v) > WIDTH_THRESHOLD { toowide_cnt += 1; continue; }
        let n = values.len();
        values.push((v, n));
    }
    let mut out = ColumnStat { id: 0, relid: 0, column: String::new(), inherited: false,
        nullfrac: 0.0, width: 0, distinct: 0.0, slots: Vec::new() };
    if samplerows == 0 { return Ok(out); }
    out.nullfrac = (null_cnt as f64 / samplerows as f64) as f32;
    // PostgreSQL derives the distinct estimate from the stored float4 null fraction.
    let nullfrac = f64::from(out.nullfrac);
    if nonnull_cnt == 0 {
        out.nullfrac = 1.0;
        out.distinct = 0.0;
        out.width = if is_variable(p.ty) { 0 } else { i32::from(p.ty.size().max(0)) };
        return Ok(out);
    }
    out.width = (total_width as f64 / nonnull_cnt as f64) as i32;
    // Without equality there is nothing to count.
    if p.ty == Type::Xml || p.ty.element() == Some(Type::Xml) { return Ok(out); }
    let values_cnt = values.len();
    let totalrows = p.totalrows;
    let mut stadistinct: f64;
    if values_cnt == 0 {
        out.distinct = (-(1.0 - nullfrac)) as f32;
        return Ok(out);
    }
    values.sort_by(|a, b| order(a.0, b.0).then(a.1.cmp(&b.1)));
    let mut num_mcv = p.target;
    let mut track: Vec<Track> = Vec::new();
    let mut xysum = 0.0f64;
    let mut ndistinct = 0usize;
    let mut nmultiple = 0usize;
    let mut dups = 0usize;
    for i in 0..values_cnt {
        let tupno = values.get(i).map_or(0, |v| v.1);
        xysum += i as f64 * tupno as f64;
        dups += 1;
        let last = i + 1 == values_cnt || match (values.get(i), values.get(i + 1)) {
            (Some(a), Some(b)) => order(a.0, b.0) != Ordering::Equal,
            _ => true,
        };
        if last {
            ndistinct += 1;
            if dups > 1 {
                nmultiple += 1;
                if track.len() < num_mcv || track.last().map_or(false, |t| dups > t.count) {
                    if track.len() < num_mcv { track.push(Track { count: 0, first: 0 }); }
                    let mut j = track.len().saturating_sub(1);
                    while j > 0 {
                        let prev = track.get(j - 1).map_or(0, |t| t.count);
                        if dups <= prev { break; }
                        let first = track.get(j - 1).map_or(0, |t| t.first);
                        if let Some(t) = track.get_mut(j) { t.count = prev; t.first = first; }
                        j -= 1;
                    }
                    if let Some(t) = track.get_mut(j) { t.count = dups; t.first = i + 1 - dups; }
                }
            }
            dups = 0;
        }
    }
    if nmultiple == 0 {
        stadistinct = -(1.0 - nullfrac);
    } else if toowide_cnt == 0 && nmultiple == ndistinct {
        stadistinct = ndistinct as f64;
    } else {
        let f1 = (ndistinct - nmultiple + toowide_cnt) as f64;
        let d = f1 + nmultiple as f64;
        let n = (samplerows - null_cnt) as f64;
        let big_n = totalrows * (1.0 - nullfrac);
        stadistinct = if big_n > 0.0 { (n * d) / ((n - f1) + f1 * n / big_n) } else { 0.0 };
        if stadistinct < d { stadistinct = d; }
        if stadistinct > big_n { stadistinct = big_n; }
        stadistinct = (stadistinct + 0.5).floor();
    }
    if stadistinct > 0.1 * totalrows { stadistinct = -(stadistinct / totalrows); }
    out.distinct = stadistinct as f32;

    if track.len() == ndistinct && toowide_cnt == 0 && stadistinct > 0.0 && track.len() <= num_mcv {
        num_mcv = track.len();
    } else {
        if num_mcv > track.len() { num_mcv = track.len(); }
        if num_mcv > 0 {
            let counts: Vec<usize> = track.iter().take(num_mcv).map(|t| t.count).collect();
            num_mcv = mcv_list(&counts, num_mcv, f64::from(out.distinct), nullfrac, samplerows, totalrows);
        }
    }
    track.truncate(num_mcv);
    if num_mcv > 0 {
        let freqs: Vec<f32> = track.iter().map(|t| (t.count as f64 / samplerows as f64) as f32).collect();
        let vals: Vec<Value> = track.iter().filter_map(|t| values.get(t.first).map(|v| v.0.clone())).collect();
        out.slots.push(Slot { kind: 1, op: p.eq, coll: p.coll, numbers: Some(freqs), element: p.ty, values: Some(vals) });
    }
    let mut num_hist = ndistinct.saturating_sub(num_mcv);
    if num_hist > p.target { num_hist = p.target + 1; }
    if num_hist >= 2 {
        track.sort_by_key(|t| t.first);
        let mut rest: Vec<&Value> = Vec::new();
        let mut src = 0usize;
        let mut j = 0usize;
        while src < values_cnt {
            match track.get(j) {
                Some(t) if src >= t.first => { src = t.first + t.count; j += 1; }
                Some(t) => {
                    for k in src..t.first { if let Some(v) = values.get(k) { rest.push(v.0); } }
                    src = t.first;
                }
                None => {
                    for k in src..values_cnt { if let Some(v) = values.get(k) { rest.push(v.0); } }
                    src = values_cnt;
                }
            }
        }
        let nvals = rest.len();
        let delta = (nvals - 1) / (num_hist - 1);
        let deltafrac = (nvals - 1) % (num_hist - 1);
        let (mut pos, mut posfrac) = (0usize, 0usize);
        let mut hist = Vec::new();
        for _ in 0..num_hist {
            if let Some(v) = rest.get(pos) { hist.push((*v).clone()); }
            pos += delta;
            posfrac += deltafrac;
            if posfrac >= num_hist - 1 { pos += 1; posfrac -= num_hist - 1; }
        }
        out.slots.push(Slot { kind: 2, op: p.lt, coll: p.coll, numbers: None, element: p.ty, values: Some(hist) });
    }
    if values_cnt > 1 {
        let n = values_cnt as f64;
        let xsum = (n - 1.0) * n / 2.0;
        let x2sum = (n - 1.0) * n * (2.0 * n - 1.0) / 6.0;
        let corr = (n * xysum - xsum * xsum) / (n * x2sum - xsum * xsum);
        out.slots.push(Slot { kind: 3, op: p.lt, coll: p.coll, numbers: Some(vec![corr as f32]), element: p.ty, values: None });
    }
    Ok(out)
}

/// `analyze_mcv_list`: drop values that are not significantly more common than the rest.
fn mcv_list(counts: &[usize], mut num_mcv: usize, stadistinct: f64, nullfrac: f64, samplerows: usize, totalrows: f64) -> usize {
    if samplerows as f64 == totalrows || totalrows <= 1.0 { return num_mcv; }
    let mut ndistinct_table = stadistinct;
    if ndistinct_table < 0.0 { ndistinct_table = -ndistinct_table * totalrows; }
    let mut sumcount: f64 = counts.iter().take(num_mcv.saturating_sub(1)).map(|&c| c as f64).sum();
    while num_mcv > 0 {
        let mut selec = 1.0 - sumcount / samplerows as f64 - nullfrac;
        selec = selec.clamp(0.0, 1.0);
        let otherdistinct = ndistinct_table - (num_mcv as f64 - 1.0);
        if otherdistinct > 1.0 { selec /= otherdistinct; }
        let last = counts.get(num_mcv - 1).copied().unwrap_or(0) as f64;
        let n_ = totalrows;
        let n = samplerows as f64;
        let k = n_ * last / n;
        let variance = n * k * (n_ - k) * (n_ - n) / (n_ * n_ * (n_ - 1.0));
        let stddev = variance.max(0.0).sqrt();
        if last > selec * n + 2.0 * stddev + 0.5 { break; }
        num_mcv -= 1;
        if num_mcv == 0 { break; }
        sumcount -= counts.get(num_mcv - 1).copied().unwrap_or(0) as f64;
    }
    num_mcv
}

struct Item { frequency: usize, delta: usize, last: usize }

/// Element statistics of an array column, added to the whole-value statistics.
fn elements(p: &Params, element: Type, elem_eq: u32, sample: &[Value], out: &mut ColumnStat) {
    let num_mcelem = p.target * 10;
    let bucket_width = (num_mcelem * 1000 / 7).max(1);
    let mut table: Vec<(Value, Item)> = Vec::new();
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    let mut element_no = 0usize;
    let mut b_current = 1usize;
    let mut analyzed = 0usize;
    let mut null_elem = 0usize;
    let mut counts: Vec<usize> = Vec::new();
    let mut total_distinct = 0usize;
    for v in sample {
        let Value::Array(_, a) = v else { continue };
        if stored_width(Type::Array(element.oid()), v) > ARRAY_WIDTH_THRESHOLD { continue; }
        analyzed += 1;
        let array_no = analyzed;
        let mut null_present = false;
        let mut distinct = 0usize;
        for x in a.unnest() {
            let Some(e) = x else { null_present = true; continue };
            let key = format_text(e).unwrap_or_default();
            let found = index.get(&key).copied();
            let slot = match found {
                Some(i) => i,
                None => { table.push((e.clone(), Item { frequency: 0, delta: b_current - 1, last: 0 })); index.insert(key, table.len() - 1); table.len() - 1 }
            };
            if let Some((_, item)) = table.get_mut(slot) {
                if found.is_some() {
                    if item.last == array_no { continue; }
                    item.frequency += 1;
                } else {
                    item.frequency = 1;
                }
                item.last = array_no;
            }
            distinct += 1;
            element_no += 1;
            if element_no % bucket_width == 0 {
                let keep: Vec<(Value, Item)> = std::mem::take(&mut table).into_iter()
                    .filter(|(_, i)| i.frequency + i.delta > b_current).collect();
                table = keep;
                index.clear();
                for (i, (e, _)) in table.iter().enumerate() { index.insert(format_text(e).unwrap_or_default(), i); }
                b_current += 1;
            }
        }
        if null_present { null_elem += 1; }
        counts.push(distinct);
        total_distinct += distinct;
    }
    if analyzed == 0 { return; }
    let cutoff = 9 * element_no / bucket_width;
    let mut keep: Vec<&(Value, Item)> = table.iter().filter(|(_, i)| i.frequency > cutoff).collect();
    keep.sort_by(|a, b| b.1.frequency.cmp(&a.1.frequency).then_with(|| order(&a.0, &b.0)));
    if keep.len() > num_mcelem { keep.truncate(num_mcelem); }
    if !keep.is_empty() {
        let maxfreq = keep.first().map_or(0, |i| i.1.frequency);
        let minfreq = keep.last().map_or(0, |i| i.1.frequency);
        keep.sort_by(|a, b| order(&a.0, &b.0));
        let n = analyzed as f64;
        let mut freqs: Vec<f32> = keep.iter().map(|i| (i.1.frequency as f64 / n) as f32).collect();
        freqs.push((minfreq as f64 / n) as f32);
        freqs.push((maxfreq as f64 / n) as f32);
        freqs.push((null_elem as f64 / n) as f32);
        let vals: Vec<Value> = keep.iter().map(|i| i.0.clone()).collect();
        out.slots.push(Slot { kind: 4, op: elem_eq, coll: p.coll, numbers: Some(freqs), element, values: Some(vals) });
    }
    counts.sort();
    let mut num_hist = if counts.is_empty() { 0 } else { p.target };
    let mut hist: Vec<f32> = Vec::new();
    if num_hist >= 2 {
        let delta = (counts.len() - 1) / (num_hist - 1);
        let deltafrac = (counts.len() - 1) % (num_hist - 1);
        let (mut pos, mut posfrac) = (0usize, 0usize);
        for _ in 0..num_hist {
            hist.push(counts.get(pos).copied().unwrap_or(0) as f32);
            pos += delta;
            posfrac += deltafrac;
            if posfrac >= num_hist - 1 { pos += 1; posfrac -= num_hist - 1; }
        }
    } else if num_hist == 1 {
        hist.push(counts.first().copied().unwrap_or(0) as f32);
    }
    hist.push((total_distinct as f64 / analyzed as f64) as f32);
    out.slots.push(Slot { kind: 5, op: elem_eq, coll: 0, numbers: Some(hist), element: Type::Int4, values: None });
}

/// Statistics for one column from its sampled values.
pub fn column(p: &Params, sample: &[Value]) -> Result<ColumnStat, SqlError> {
    let mut stat = scalar(p, sample)?;
    if let Some(e) = p.ty.element() {
        let elem_eq = eq_operator(e);
        elements(p, e, elem_eq, sample, &mut stat);
    }
    Ok(stat)
}

/// B-tree `=` operator OID for a type, as `pg_statistic.staop` records it.
pub fn eq_operator(ty: Type) -> u32 {
    if ty.element().is_some() { return 1070; }
    match ty.oid() {
        16 => 91, 17 => 1955, 20 => 410, 21 => 94, 23 => 96, 25 | 1043 => 98, 700 => 620, 701 => 670,
        1042 => 1054, 1082 => 1093, 1083 => 1108, 1114 => 2060, 1184 => 1320, 1186 => 1330, 1266 => 1550,
        1700 => 1752, 2950 => 2972, 869 | 650 => 1201, 829 => 1220, 114 | 3802 => 3240,
        _ => 0,
    }
}

/// B-tree `<` operator OID for a type.
pub fn lt_operator(ty: Type) -> u32 {
    if ty.element().is_some() { return 1072; }
    match ty.oid() {
        16 => 58, 17 => 1957, 20 => 412, 21 => 95, 23 => 97, 25 | 1043 => 664, 700 => 622, 701 => 672,
        1042 => 1058, 1082 => 1095, 1083 => 1110, 1114 => 2062, 1184 => 1322, 1186 => 1332, 1266 => 1552,
        1700 => 1754, 2950 => 2974, 869 | 650 => 1203, 829 => 1222, 3802 => 3242,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(target: usize, rows: usize) -> Params {
        Params { ty: Type::Int4, target, totalrows: rows as f64, eq: eq_operator(Type::Int4), lt: lt_operator(Type::Int4), coll: 0 }
    }

    #[test]
    fn few_distinct_values_are_all_common() {
        let sample: Vec<Value> = (0..100).map(|i| Value::Int4(i % 5)).collect();
        let s = column(&params(100, 100), &sample).unwrap_or_else(|_| ColumnStat { id: 0, relid: 0, column: String::new(),
            inherited: false, nullfrac: 1.0, width: 0, distinct: 0.0, slots: Vec::new() });
        assert!(s.nullfrac == 0.0);
        assert!(s.width == 4);
        assert!(s.distinct == 5.0);
        assert!(s.slots.iter().filter(|x| x.kind == 1).count() == 1);
        assert!(s.slots.iter().all(|x| x.kind != 2));
    }

    #[test]
    fn unique_values_have_negative_distinct_and_a_histogram() {
        let sample: Vec<Value> = (0..100).map(Value::Int4).collect();
        let s = column(&params(100, 100), &sample);
        assert!(s.is_ok());
        let s = s.ok().unwrap_or_else(|| ColumnStat { id: 0, relid: 0, column: String::new(), inherited: false,
            nullfrac: 0.0, width: 0, distinct: 0.0, slots: Vec::new() });
        assert!(s.distinct == -1.0);
        assert!(s.slots.iter().all(|x| x.kind != 1));
        assert!(s.slots.iter().filter(|x| x.kind == 2).count() == 1);
        assert!(s.slots.iter().any(|x| x.kind == 3));
    }

    #[test]
    fn nulls_are_counted_and_an_empty_sample_is_total() {
        let sample = vec![Value::Null, Value::Int4(1), Value::Null, Value::Int4(1)];
        let s = column(&params(100, 4), &sample);
        assert!(s.as_ref().map(|x| x.nullfrac).ok() == Some(0.5));
        assert!(column(&params(100, 0), &[]).is_ok());
    }
}
