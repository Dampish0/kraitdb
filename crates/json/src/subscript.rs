//! Assignment through jsonb subscripts, `j['a'][3] = '1'`. Unlike jsonb_set
//! it creates every missing part of the path, padding arrays with nulls.
use super::*;

/// The most elements an array may be padded to: what PostgreSQL's allocator allows.
const MOST: usize = 33_554_431;

fn integer(s: &str) -> Option<i32> {
    s.trim_start_matches(|c: char| c.is_ascii_whitespace()).parse::<i32>().ok()
}

fn pad(a: &mut Vec<Jsonb>, n: usize) -> Res<()> {
    if n >= MOST {
        return Err(err("54000", &format!("number of jsonb array elements exceeds the maximum allowed ({})", MOST)));
    }
    while a.len() < n { a.push(node(Null)); }
    Ok(())
}

/// `value` inside the containers that `path` names.
fn build(path: &[&str], value: Jsonb) -> Res<Jsonb> {
    let mut out = value;
    for key in path.iter().rev() {
        out = node(match integer(key) {
            Some(n) => {
                let mut a = Vec::new();
                pad(&mut a, usize::try_from(n).unwrap_or(0))?;
                a.push(out);
                Arr(a)
            }
            None => Obj(vec![(key.to_string(), out)]),
        });
    }
    Ok(out)
}

fn put(v: &mut Jsonb, path: &[&str], level: usize, value: Jsonb) -> Res<()> {
    let Some((key, rest)) = path.split_first() else { *v = value; return Ok(()); };
    depth(level)?;
    let place = level.saturating_add(1);
    match &mut v.v {
        Obj(o) => match o.binary_search_by(|(k, _)| key_cmp(k, key)) {
            Ok(i) => match o.get_mut(i) {
                Some(pair) => put(&mut pair.1, rest, place, value),
                None => Ok(()),
            },
            Err(i) => {
                if key.contains('\0') { return Err(invalid("invalid object key")); }
                o.insert(i.min(o.len()), (key.to_string(), build(rest, value)?));
                Ok(())
            }
        },
        Arr(a) => {
            let n = integer(key).ok_or_else(|| SqlError::new("22P02",
                format!("path element at position {} is not an integer: \"{}\"", place, key)))?;
            let i = match usize::try_from(n) {
                Ok(i) => i,
                Err(_) => a.len().checked_sub(n.unsigned_abs() as usize).ok_or_else(||
                    invalid(&format!("path element at position {} is out of range: {}", place, n)))?,
            };
            if let Some(item) = a.get_mut(i) { return put(item, rest, place, value); }
            let item = build(rest, value)?;
            pad(a, i)?;
            a.push(item);
            Ok(())
        }
        _ => Err(invalid("cannot replace existing key").with_detail(
            "The path assumes key is a composite object, but it is a scalar value.".to_string())),
    }
}

impl Jsonb {
    /// `base` with `value` at `path`. SQL NULL as the base starts from an
    /// empty array or object, and as the value it is a JSON null.
    pub fn assign(base: Option<&Self>, path: &[&str], array: bool, value: Option<&Self>) -> Res<Self> {
        let mut out = match base {
            Some(v) => v.clone(),
            None => node(if array { Arr(Vec::new()) } else { Obj(Vec::new()) }),
        };
        put(&mut out, path, 0, value.map_or_else(|| node(Null), Jsonb::clone))?;
        out.checked()
    }
}
