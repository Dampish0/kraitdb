use super::*;

type Seq = Vec<Jsonb>;

fn suppressible(e: &SqlError) -> bool {
    e.code.starts_with("2203") || matches!(e.code, "22003" | "22012" | "22P02")
}

fn integer(n: i64) -> Jsonb { node(Num(Numeric::from_i64(n))) }
fn boolean(b: Option<bool>) -> Jsonb { node(b.map(Bool).unwrap_or(Null)) }
fn truth(v: &[Jsonb]) -> Option<bool> {
    if v.len() != 1 { return None; }
    match v.first()?.v { Bool(b) => Some(b), _ => None }
}

// PostgreSQL exposes container offsets as keyvalue().id. Walk its logical
// layout (four-byte alignment, short numerics) without storing that layout.
fn positions(v: &mut Jsonb, mut pos: usize) -> usize {
    if matches!(v.v, Obj(_) | Arr(_) | Num(_)) { pos = (pos + 3) & !3; }
    v.span.0 = pos;
    match &mut v.v {
        Arr(a) => {
            pos += 4 + 4 * a.len();
            for x in a { pos = positions(x, pos); }
        }
        Obj(o) => {
            pos += 4 + 8 * o.len();
            for (key, _) in o.iter() { pos += key.len(); }
            for (_, x) in o { pos = positions(x, pos); }
        }
        Num(n) => {
            let bytes = n.send();
            let weight = i16::from_be_bytes([bytes.get(2).copied().unwrap_or(0), bytes.get(3).copied().unwrap_or(0)]);
            let short = (-64..=63).contains(&weight) && n.scale().unwrap_or(0) <= 63;
            pos += bytes.len().saturating_sub(if short { 2 } else { 0 });
        }
        Str(s) => pos += s.len(),
        _ => {}
    }
    v.span.1 = pos;
    pos
}

impl JsonPath {
    fn run(&self, value: &Jsonb, vars: Option<&Jsonb>, silent: bool) -> Res<(Seq, bool)> {
        if let Some(v) = vars {
            if !matches!(v.v, Obj(_)) {
                return Err(invalid("\"vars\" argument is not an object")
                    .with_detail("Jsonpath parameters should be encoded as key-value pairs of \"vars\" object.".to_string()));
            }
        }
        let mut root = value.clone();
        positions(&mut root, 0);
        let mut env = Eval { root: &root, vars, strict: self.strict, budget: 128 * 1024 * 1024, stopped: false };
        match env.eval(&self.expr, &root, 0, silent) {
            Ok(values) => Ok((values, env.stopped)),
            Err(e) if silent && suppressible(&e) => Ok((Vec::new(), true)),
            Err(e) => Err(e),
        }
    }

    /// jsonb_path_query. None for vars means an empty parameter object.
    pub fn query(&self, value: &Jsonb, vars: Option<&Jsonb>, silent: bool) -> Res<Vec<Jsonb>> {
        Ok(self.run(value, vars, silent)?.0)
    }

    /// jsonb_path_query_array.
    pub fn query_array(&self, value: &Jsonb, vars: Option<&Jsonb>, silent: bool) -> Res<Jsonb> {
        node(Arr(self.query(value, vars, silent)?)).checked()
    }

    /// jsonb_path_query_first.
    pub fn query_first(&self, value: &Jsonb, vars: Option<&Jsonb>, silent: bool) -> Res<Option<Jsonb>> {
        Ok(self.query(value, vars, silent)?.into_iter().next())
    }

    /// jsonb_path_exists. For @? use None and true.
    pub fn exists(&self, value: &Jsonb, vars: Option<&Jsonb>, silent: bool) -> Res<Option<bool>> {
        let (values, stopped) = self.run(value, vars, silent)?;
        if stopped && (self.strict || values.is_empty()) { return Ok(None); }
        Ok(Some(!values.is_empty()))
    }

    /// jsonb_path_match. For @@ use None and true.
    pub fn matches(&self, value: &Jsonb, vars: Option<&Jsonb>, silent: bool) -> Res<Option<bool>> {
        let values = self.query(value, vars, silent)?;
        if let Some(b) = truth(&values) { return Ok(Some(b)); }
        if silent || (values.len() == 1 && matches!(values.first().map(|x| &x.v), Some(Null))) {
            return Ok(None);
        }
        Err(err("22038", "single boolean result is expected"))
    }
}

struct Eval<'a> {
    root: &'a Jsonb,
    vars: Option<&'a Jsonb>,
    strict: bool,
    budget: usize,
    stopped: bool,
}

impl Eval<'_> {
    // Limit sequence expansion, including repeated recursive descent.
    fn push(&mut self, out: &mut Seq, v: &Jsonb) -> Res<()> {
        let cost = v.span.1.saturating_sub(v.span.0).saturating_add(64);
        self.budget = self.budget.checked_sub(cost)
            .ok_or_else(|| err("54000", "jsonpath result is too large"))?;
        out.push(v.clone());
        Ok(())
    }

    fn eval(&mut self, e: &Expr, at: &Jsonb, last: i64, silent: bool) -> Res<Seq> {
        match e {
            Root => Ok(vec![self.root.clone()]),
            Current => Ok(vec![at.clone()]),
            Last => Ok(vec![integer(last)]),
            Literal(v) => Ok(vec![v.clone()]),
            Var(k) => match self.vars.and_then(|v| v.field(k)) {
                Some(x) => Ok(vec![x.clone()]),
                None => Err(SqlError::new("42704", format!("could not find jsonpath variable \"{}\"", k))),
            },
            Access(base, step) => {
                let seq = self.eval(base, at, last, silent)?;
                let mut out = Vec::new();
                let unwrap = !self.strict && match step {
                    Field(_) | Members | Filter(_) => true,
                    Method(name, _) => name != "size" && name != "type",
                    _ => false,
                };
                for v in &seq {
                    for item in items(v, unwrap) {
                        if let Err(e) = self.apply(item, step, at, last, &mut out) {
                            if silent && suppressible(&e) {
                                self.stopped = true;
                                return Ok(out);
                            }
                            return Err(e);
                        }
                    }
                }
                Ok(out)
            }
            Unary(op, x) if op == "-" || op == "+" => {
                let mut out = Vec::new();
                for v in &self.eval(x, at, last, false)? {
                    for item in items(v, !self.strict) {
                        if let Num(n) = &item.v {
                            out.push(node(Num(if op == "-" { n.neg() } else { n.clone() })));
                        } else {
                            return Err(SqlError::new("2203B", format!(
                                "operand of unary jsonpath operator {} is not a numeric value", op)));
                        }
                    }
                }
                Ok(out)
            }
            Binary(op, a, b) if precedence(op) >= 4 => {
                let x = self.operand(a, at, last, op, "left")?;
                let y = self.operand(b, at, last, op, "right")?;
                let n = match op.as_str() {
                    "+" => x.add(&y)?,
                    "-" => x.sub(&y)?,
                    "*" => x.mul(&y)?,
                    "/" => x.div(&y)?,
                    _ => x.modulo(&y)?,
                };
                Ok(vec![node(Num(n))])
            }
            _ => Ok(vec![boolean(self.predicate(e, at, last)?)]),
        }
    }

    fn operand(&mut self, x: &Expr, at: &Jsonb, last: i64, op: &str, side: &str) -> Res<Numeric> {
        let seq = self.eval(x, at, last, false)?;
        single_number(&seq, !self.strict).ok_or_else(|| SqlError::new("22038",
            format!("{} operand of jsonpath operator {} is not a single numeric value", side, op)))
    }

    fn predicate(&mut self, e: &Expr, at: &Jsonb, last: i64) -> Res<Option<bool>> {
        match self.test(e, at, last) {
            Err(e) if suppressible(&e) => Ok(None),
            other => other,
        }
    }

    fn test(&mut self, e: &Expr, at: &Jsonb, last: i64) -> Res<Option<bool>> {
        match e {
            Unary(op, x) if op == "exists" => Ok(Some(!self.eval(x, at, last, false)?.is_empty())),
            Unary(op, x) if op == "is unknown" => Ok(Some(self.predicate(x, at, last)?.is_none())),
            Unary(op, x) if op == "!" => Ok(self.predicate(x, at, last)?.map(|b| !b)),
            Binary(op, x, y) if op == "&&" || op == "||" => {
                let stop = op == "||";
                let a = self.predicate(x, at, last)?;
                if a == Some(stop) { return Ok(a); }
                let b = self.predicate(y, at, last)?;
                if b == Some(stop) { return Ok(b); }
                if a.is_none() || b.is_none() { Ok(None) } else { Ok(Some(!stop)) }
            }
            Binary(op, x, y) => {
                let left = self.eval(x, at, last, false)?;
                let right = self.eval(y, at, last, false)?;
                let mut found = false;
                let mut unknown = false;
                for a in &left {
                    for x in items(a, !self.strict) {
                        for b in &right {
                            for y in items(b, !self.strict && op != "starts with") {
                                match compare(x, op, y) {
                                    None if self.strict => return Ok(None),
                                    None => unknown = true,
                                    Some(true) if !self.strict => return Ok(Some(true)),
                                    Some(true) => found = true,
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                if unknown && !found { Ok(None) } else { Ok(Some(found)) }
            }
            Regex(x, pattern, flags) => {
                let mut result = Some(false);
                for v in &self.eval(x, at, last, false)? {
                    for item in items(v, !self.strict) {
                        if let Str(s) = &item.v {
                            if crate::pattern::matches(s, pattern, flags)? {
                                if !self.strict { return Ok(Some(true)); }
                                result = Some(true);
                            }
                        } else if self.strict { return Ok(None); } else { result = None; }
                    }
                }
                Ok(result)
            }
            _ => Ok(truth(&self.eval(e, at, last, false)?)),
        }
    }

    fn range_index(&mut self, x: &Expr, at: &Jsonb, last: i64) -> Res<i64> {
        let seq = self.eval(x, at, last, false)?;
        let n = single_number(&seq, false)
            .ok_or_else(|| err("22033", "jsonpath array subscript is not a single numeric value"))?;
        Ok(n.trunc(0).to_i32()? as i64)
    }

    fn apply(&mut self, v: &Jsonb, step: &Step, at: &Jsonb, last: i64, out: &mut Seq) -> Res<()> {
        match step {
            Field(k) => {
                if let Some(child) = v.field(k) { self.push(out, child)?; }
                else if self.strict {
                    if !matches!(v.v, Obj(_)) {
                        return Err(err("2203A", "jsonpath member accessor can only be applied to an object"));
                    }
                    return Err(SqlError::new("2203A", format!("JSON object does not contain key \"{}\"", k)));
                }
            }
            Members => {
                if let Obj(o) = &v.v {
                    for (_, x) in o { self.push(out, x)?; }
                } else if self.strict {
                    return Err(err("2203C", "jsonpath wildcard member accessor can only be applied to an object"));
                }
            }
            Elements => {
                if self.strict && !matches!(v.v, Arr(_)) {
                    return Err(err("22039", "jsonpath wildcard array accessor can only be applied to an array"));
                }
                for x in items(v, true) { self.push(out, x)?; }
            }
            Index(ranges) => {
                if self.strict && !matches!(v.v, Arr(_)) {
                    return Err(err("22039", "jsonpath array accessor can only be applied to an array"));
                }
                let a = items(v, true);
                let end = a.len() as i64 - 1;
                for (left, right) in ranges {
                    let lo = self.range_index(left, at, end)?;
                    let hi = if let Some(r) = right { self.range_index(r, at, end)? } else { lo };
                    if self.strict && (lo < 0 || hi > end || hi < lo) {
                        return Err(err("22033", "jsonpath array subscript is out of bounds"));
                    }
                    for i in lo.max(0)..=hi.min(end) {
                        if let Some(x) = a.get(i as usize) { self.push(out, x)?; }
                    }
                }
            }
            Descend(lo, hi) => self.descend(v, *lo, *hi, 0, out)?,
            Filter(x) => if self.predicate(x, v, last)? == Some(true) { self.push(out, v)?; },
            Method(name, _) if name == "keyvalue" => {
                if let Obj(o) = &v.v {
                    for (k, x) in o {
                        let pair = node(Obj(vec![
                            ("id".to_string(), integer(v.span.0 as i64)),
                            ("key".to_string(), node(Str(k.clone()))),
                            ("value".to_string(), x.clone()),
                        ])).checked()?;
                        self.push(out, &pair)?;
                    }
                } else { return Err(err("2203C", "jsonpath item method .keyvalue() can only be applied to an object")); }
            }
            Method(name, args) => self.push(out, &method(v, name, args, self.strict)?)?,
        }
        Ok(())
    }

    fn descend(&mut self, v: &Jsonb, lo: usize, hi: usize, d: usize, out: &mut Seq) -> Res<()> {
        let leaf = !matches!(v.v, Arr(_) | Obj(_));
        if d >= lo || (lo == usize::MAX && leaf) { self.push(out, v)?; }
        if d < hi {
            match &v.v {
                Arr(a) => for x in a { self.descend(x, lo, hi, d + 1, out)?; },
                Obj(o) => for (_, x) in o { self.descend(x, lo, hi, d + 1, out)?; },
                _ => {}
            }
        }
        Ok(())
    }
}

fn items(v: &Jsonb, unwrap: bool) -> &[Jsonb] {
    if unwrap {
        if let Arr(a) = &v.v { return a.as_slice(); }
    }
    std::slice::from_ref(v)
}

fn single_number(seq: &[Jsonb], unwrap: bool) -> Option<Numeric> {
    if seq.len() != 1 { return None; }
    let a = items(seq.first()?, unwrap);
    if a.len() != 1 { return None; }
    if let Num(n) = &a.first()?.v { Some(n.clone()) } else { None }
}

fn compare(a: &Jsonb, op: &str, b: &Jsonb) -> Option<bool> {
    if op == "starts with" {
        if let (Str(x), Str(y)) = (&a.v, &b.v) { return Some(x.starts_with(y.as_str())); }
        return None;
    }
    if matches!(a.v, Null) || matches!(b.v, Null) {
        return Some(match op {
            "==" => a == b,
            "!=" => a != b,
            "<=" | ">=" => a == b,
            _ => false,
        });
    }
    if a.kind() != b.kind() || matches!(a.v, Arr(_) | Obj(_)) { return None; }
    Some(match op {
        "==" => a == b,
        "!=" => a != b,
        "<=" => a <= b,
        ">=" => a >= b,
        "<" => a < b,
        _ => a > b,
    })
}

fn wrong(name: &str, allowed: &str) -> SqlError {
    SqlError::new("22036", format!("jsonpath item method .{}() can only be applied to {}", name, allowed))
}

fn method(v: &Jsonb, name: &str, args: &[i32], strict: bool) -> Res<Jsonb> {
    match name {
        "type" => return Ok(node(Str(v.kind().to_string()))),
        "size" => {
            if let Arr(a) = &v.v { return Ok(integer(a.len() as i64)); }
            if strict { return Err(err("22039", "jsonpath item method .size() can only be applied to an array")); }
            return Ok(integer(1));
        }
        "abs" | "ceiling" | "floor" => {
            if let Num(n) = &v.v {
                let x = match name {
                    "abs" => n.abs(),
                    "ceiling" => n.ceil()?,
                    _ => n.floor()?,
                };
                return Ok(node(Num(x)));
            }
            return Err(wrong(name, "a numeric value"));
        }
        "string" => {
            if matches!(v.v, Bool(_) | Num(_) | Str(_)) {
                return Ok(node(Str(v.text().unwrap_or_default())));
            }
            return Err(wrong(name, "a boolean, string, numeric, or datetime value"));
        }
        "datetime" => return Err(err("0A000", "jsonpath item method .datetime() is not supported")),
        _ => {}
    }
    let ty = match name {
        "number" | "decimal" => "numeric",
        "double" => "double precision",
        _ => name,
    };
    let bad = || SqlError::new("22036", format!("argument \"{}\" of jsonpath item method .{}() is invalid for type {}",
        v.text().unwrap_or_default(), name, ty));
    if name == "boolean" {
        let b = match &v.v {
            Bool(b) => *b,
            Num(n) => n.to_string().parse::<i32>().map_err(|_| bad())? != 0,
            Str(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "tru" | "tr" | "t" | "yes" | "ye" | "y" | "on" | "1" => true,
                "false" | "fals" | "fal" | "fa" | "f" | "no" | "n" | "off" | "of" | "0" => false,
                _ => return Err(bad()),
            }
            _ => return Err(wrong(name, "a boolean, string, or numeric value")),
        };
        return Ok(node(Bool(b)));
    }
    if !matches!(v.v, Str(_) | Num(_)) { return Err(wrong(name, "a string or numeric value")); }
    if name == "integer" || name == "bigint" {
        let n = match &v.v {
            Num(n) => n.to_i64().map_err(|_| bad())?,
            Str(s) => s.trim().parse::<i64>().map_err(|_| bad())?,
            _ => return Err(bad()),
        };
        if name == "integer" && i32::try_from(n).is_err() { return Err(bad()); }
        return Ok(integer(n));
    }
    let mut n = match &v.v {
        Num(n) => n.clone(),
        Str(s) => Numeric::parse(s).map_err(|_| bad())?,
        _ => return Err(bad()),
    };
    if !n.is_finite() {
        return Err(SqlError::new("22036", format!(
            "NaN or Infinity is not allowed for jsonpath item method .{}()", name)));
    }
    if name == "double" && matches!(v.v, Str(_)) {
        n = Numeric::from_f64(n.to_f64().map_err(|_| bad())?).map_err(|_| bad())?;
    } else if name == "decimal" {
        if let Some(p) = args.first() {
            let scale = args.get(1).copied().unwrap_or(0);
            if !(1..=1000).contains(p) {
                return Err(invalid(&format!("NUMERIC precision {} must be between 1 and 1000", p)));
            }
            if !(-1000..=1000).contains(&scale) {
                return Err(invalid(&format!("NUMERIC scale {} must be between -1000 and 1000", scale)));
            }
            n = n.coerce(*p, scale).map_err(|_| bad())?;
        }
    }
    Ok(node(Num(n)))
}
