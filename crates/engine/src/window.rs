//! Window evaluation operates on grouped rows, before final projection.
//! Keep peer boundaries separate from physical positions so ROWS, GROUPS
//! and RANGE can share the same exclusion and value-selection code.
use super::*;
use bind::AggSpec;
use sql::Edge;

pub fn builtin(name: &str) -> bool {
    matches!(name,"row_number"|"rank"|"dense_rank"|"percent_rank"|"cume_dist"|"ntile"|
        "lag"|"lead"|"first_value"|"last_value"|"nth_value")
}

#[derive(Clone,Debug,PartialEq)]
pub struct Call {
    name: String,
    slot: usize,
    args: Vec<Bound>,
    agg: Option<AggSpec>,
    keys: Vec<SortKey>,
    split: usize,
    frame: Frame,
}

#[derive(Clone,Debug,PartialEq)]
struct Frame {
    unit: String,
    start: Boundary,
    end: Boundary,
    exclude: String,
}

#[derive(Clone,Debug,PartialEq)]
enum Boundary { Unbounded, Current, Offset(bool,Bound) }

fn invalid(msg: &str,at: usize) -> SqlError { SqlError::at("42P20",msg.to_string(),at) }

impl Binder<'_> {
    /// Named definitions are expanded once in declaration order. Copying
    /// via parentheses has stricter rules than a direct OVER name.
    pub fn resolve_window(&self,w: &sql::Window) -> Result<sql::Window,SqlError> {
        let mut out = w.clone();
        if let Some(id) = &w.base {
            let (_,base) = self.named.iter().find(|(k,_)| k.name == id.name)
                .ok_or_else(|| SqlError::at("42704",format!("window \"{}\" does not exist",id.name),id.position))?;
            if w.direct { return Ok(base.clone()); }
            let conflict = if !w.partition.is_empty() { Some("PARTITION BY clause") }
                else if !base.order.is_empty() && !w.order.is_empty() { Some("ORDER BY clause") }
                else { None };
            if let Some(c) = conflict {
                return Err(invalid(&format!("cannot override {} of window \"{}\"",c,id.name),id.position));
            }
            if base.frame.is_some() {
                return Err(invalid(&format!("cannot copy window \"{}\" because it has a frame clause",id.name),id.position));
            }
            out.partition = base.partition.clone();
            if out.order.is_empty() { out.order = base.order.clone(); }
            out.base = None;
        }
        Ok(out)
    }

    pub fn window_call(&mut self, name: &str, mut args: Vec<Bound>, agg: Option<AggSpec>,
        w: &sql::Window, at: usize) -> Result<Bound,SqlError> {
        use Type::*;
        let n = args.len();
        let ty = if let Some(a) = &agg { a.ty } else {
            match (name,n) {
                ("row_number"|"rank"|"dense_rank",0) => Int8,
                ("percent_rank"|"cume_dist",0) => Float8,
                ("ntile",1) => {
                    let a = args.first_mut().ok_or_else(scalar::bad)?;
                    *a = self.coerce_implicit(a.clone(),Int4)?;
                    Int4
                }
                ("lag"|"lead",1..=3) | ("first_value"|"last_value",1) | ("nth_value",2) => {
                    if let Some(a) = args.get_mut(1) { *a = self.coerce_implicit(a.clone(),Int4)?; }
                    let mut first = args.first().ok_or_else(scalar::bad)?.clone();
                    if let Some(last) = args.get_mut(2) {
                        let t = bind::common_type(&[first.clone(),last.clone()],name)?;
                        first = self.coerce_implicit(first,t)?;
                        *last = self.coerce_implicit(last.clone(),t)?;
                    }
                    if first.ty == Unknown { first = self.coerce_implicit(first,Text)?; }
                    let t = first.ty;
                    *args.first_mut().ok_or_else(scalar::bad)? = first;
                    t
                }
                _ if !builtin(name) => return Err(SqlError::at("42809",format!("OVER specified, but {} is not a window function nor an aggregate function",name),at)),
                _ => return Err(bind::not_exist_function(name,&args,at)),
            }
        };
        let w = self.resolve_window(w)?;
        let mut keys = Vec::new();
        let old = self.clause;
        self.clause = "window definitions";
        for e in &w.partition {
            keys.push(SortKey { bound:self.bind(e)?, descending:false, nulls_first:false });
        }
        let split = keys.len();
        for k in &w.order {
            keys.push(SortKey { bound:self.bind(&k.expr)?, descending:k.descending, nulls_first:k.nulls_first.unwrap_or(k.descending) });
        }
        let frame = if let Some(f) = &w.frame {
            if f.unit == "groups" && w.order.is_empty() {
                return Err(invalid("GROUPS mode requires an ORDER BY clause",f.position));
            }
            let mut bind_edge = |edge: &Edge| -> Result<Boundary,SqlError> {
                let e = match edge {
                    Edge::Current => return Ok(Boundary::Current),
                    Edge::Before(None) | Edge::After(None) => return Ok(Boundary::Unbounded),
                    Edge::Before(Some(e)) | Edge::After(Some(e)) => e,
                };
                let ty = if f.unit == "range" {
                    if w.order.len() != 1 {
                        return Err(invalid("RANGE with offset PRECEDING/FOLLOWING requires exactly one ORDER BY column",f.position));
                    }
                    match keys.get(split).ok_or_else(scalar::bad)?.bound.ty {
                        Date | Timestamp | Timestamptz => Interval,
                        Int2 | Int4 | Int8 => Int8,
                        Float4 | Float8 => Float8,
                        Numeric => Numeric,
                        t => return Err(SqlError::at("0A000",format!("RANGE with offset PRECEDING/FOLLOWING is not supported for column type {}",t.name()),f.position)),
                    }
                } else { Int8 };
                // Columns of outer queries are fine.
                let (name,clause) = match f.unit.as_str() {
                    "range" => ("RANGE","window RANGE"), "groups" => ("GROUPS","window GROUPS"), _ => ("ROWS","window ROWS"),
                };
                let scope = self.scope.map(|s| s.barring(name));
                let mut binder = Binder::new(scope.as_ref(),clause);
                binder.engine = self.engine;
                let b = binder.bind(e)?;
                Ok(Boundary::Offset(matches!(edge,Edge::After(_)),binder.coerce_implicit(b,ty)?))
            };
            Frame { unit:f.unit.clone(), exclude:f.exclude.clone(), start:bind_edge(&f.start)?, end:bind_edge(&f.end)? }
        } else {
            Frame { unit:"range".to_string(),exclude:String::new(),start:Boundary::Unbounded,end:Boundary::Current }
        };
        self.clause = old;
        self.in_window = false;
        let mut call = Call { name:name.to_string(),slot:0,args,agg,keys,split,frame };
        for saved in &self.windows {
            call.slot = saved.slot;
            if *saved == call { return Ok(Bound::new(Kind::Extra(saved.slot),ty,at)); }
        }
        call.slot = self.extra;
        let b = Bound::new(Kind::Extra(call.slot),ty,at);
        self.extra = self.extra.saturating_add(1);
        self.windows.push(call);
        Ok(b)
    }
}

/// Extra slots grow backwards, independent of how many aggregate calls
/// get discovered while binding ORDER BY.
pub fn put(values: &mut Row,slot: usize,v: Value) -> Result<(),SqlError> {
    *values.iter_mut().rev().nth(slot).ok_or_else(scalar::bad)? = v;
    Ok(())
}

pub struct Input {
    pub row: Row,
    pub finished: Row,
    pub set: usize,
    pub keys: Row,
}

impl Input {
    fn value(&self,contexts: &[Execution],b: &Bound) -> Result<Value,SqlError> {
        eval(contexts.get(self.set).ok_or_else(scalar::bad)?,b,&self.row,&self.finished)
    }
}

impl Call {
    /// The expression whose values the call gives, if it is the one that
    /// writes `slot`.
    pub(crate) fn value_of(&self, slot: usize) -> Option<&Bound> {
        if self.slot != slot { return None; }
        self.agg.as_ref().and_then(|a| a.arg.as_ref()).or_else(|| self.args.first())
    }

    pub fn expressions(&self) -> Vec<&Bound> {
        let mut v: Vec<_> = self.args.iter().collect();
        v.extend(self.keys.iter().map(|k| &k.bound));
        if let Some(a) = &self.agg {
            v.extend(a.arg.iter());
            v.extend(a.separator.iter());
            v.extend(a.filter.iter());
        }
        for edge in [&self.frame.start,&self.frame.end] {
            if let Boundary::Offset(_,b) = edge { v.push(b); }
        }
        v
    }

    /// Sort once per specification. Peer starts include a partition-end
    /// sentinel, so every group is a half-open interval.
    pub fn run(&self,contexts: &[Execution],rows: &mut [Input]) -> Result<(),SqlError> {
        let db = contexts.first().ok_or_else(scalar::bad)?;
        for r in rows.iter_mut() {
            db.engine.check_cancel()?;
            r.keys.clear();
            for key in &self.keys { r.keys.push(r.value(contexts,&key.bound)?); }
            if !r.keys.is_empty() { db.hold(crate::memory::row_bytes(&r.keys))?; }
        }
        if !self.keys.is_empty() {
            rows.sort_by(|a,b| compare_keys(&a.keys,&b.keys,&self.keys));
        }
        let part = self.keys.get(..self.split).ok_or_else(scalar::bad)?;
        let mut start = 0usize;
        while let Some(first) = rows.get(start) {
            let mut end = start.saturating_add(1);
            let mut peers = vec![0usize];
            while let Some(r) = rows.get(end) {
                if compare_keys(&first.keys,&r.keys,part) != Ordering::Equal { break; }
                let prev = rows.get(end.saturating_sub(1)).ok_or_else(scalar::bad)?;
                if compare_keys(&prev.keys,&r.keys,&self.keys) != Ordering::Equal { peers.push(end.saturating_sub(start)); }
                end = end.saturating_add(1);
            }
            peers.push(end.saturating_sub(start));
            let slice = rows.get_mut(start..end).ok_or_else(scalar::bad)?;
            self.partition(contexts,slice,&peers)?;
            start = end;
        }
        Ok(())
    }

    fn partition(&self,contexts: &[Execution],rows: &mut [Input],peers: &[usize]) -> Result<(),SqlError> {
        let db = contexts.first().ok_or_else(scalar::bad)?;
        let n = rows.len();
        let mut group = 0usize;
        let mut running = self.agg.as_ref().map(AggState::new);
        let mut tree = Vec::new();
        let mut cursor = 0usize;
        let mut previous = None;
        let mut result = Value::Null;
        for i in 0..n {
            db.engine.check_cancel()?;
            if peers.get(group.saturating_add(1)) == Some(&i) { group = group.saturating_add(1); }
            let lo = *peers.get(group).ok_or_else(scalar::bad)?;
            let hi = *peers.get(group.saturating_add(1)).ok_or_else(scalar::bad)?;
            let arg = |pos: usize,k: usize| -> Result<Value,SqlError> {
                let b = self.args.get(k).ok_or_else(scalar::bad)?;
                rows.get(pos).ok_or_else(scalar::bad)?.value(contexts,b)
            };
            // Of what a frame's aggregate collects, only the value stays.
            let mark = db.engine.memory.mark();
            let value = match self.name.as_str() {
                "row_number" => Value::Int8(i.saturating_add(1) as i64),
                "rank" => Value::Int8(lo.saturating_add(1) as i64),
                "dense_rank" => Value::Int8(group.saturating_add(1) as i64),
                "percent_rank" => Value::Float8(lo as f64 / n.saturating_sub(1).max(1) as f64),
                "cume_dist" => Value::Float8(hi as f64 / n as f64),
                "ntile" => match arg(0,0)? {
                    Value::Int4(k) if k <= 0 => return Err(SqlError::new("22014","argument of ntile must be greater than zero".to_string())),
                    Value::Int4(k) => {
                        let size = n / k as usize;
                        let big = n % k as usize;
                        let cut = big.saturating_mul(size.saturating_add(1));
                        let bucket = if i < cut { i / size.saturating_add(1) }
                            else { big.saturating_add(i.saturating_sub(cut) / size.max(1)) };
                        Value::Int4(bucket.saturating_add(1) as i32)
                    }
                    _ => Value::Null,
                },
                "lead"|"lag" => {
                    let delta = if self.args.len() > 1 { arg(i,1)? } else { Value::Int4(1) };
                    if let Value::Int4(d) = delta {
                        let d = if self.name == "lag" { -(d as i64) } else { d as i64 };
                        let pos = (i as i64).saturating_add(d);
                        if pos >= 0 && (pos as usize) < n { arg(pos as usize,0)? }
                        else if self.args.len() == 3 { arg(i,2)? } else { Value::Null }
                    } else { Value::Null }
                }
                _ => {
                    let edge = |b: &Boundary,end| self.boundary(db,rows,peers,i,group,b,end);
                    let a = edge(&self.frame.start,false)?;
                    let b = edge(&self.frame.end,true)?;
                    let ranges = spans(a,b,lo,hi,i,&self.frame.exclude);
                    if let Some(spec) = &self.agg {
                        if previous != Some((a,b)) || !self.frame.exclude.is_empty() {
                            let mut answer = None;
                            if a == 0 && self.frame.exclude.is_empty() && b >= cursor {
                                if let Some(state) = &mut running {
                                    for r in rows.get(cursor..b).ok_or_else(scalar::bad)? {
                                        state.step(contexts.get(r.set).ok_or_else(scalar::bad)?,spec,&r.row,&r.finished)?;
                                    }
                                    cursor = b;
                                    answer = state.peek(db,spec)?;
                                }
                            }
                            if let Some(v) = answer { result = v; }
                            else {
                                running = None;
                                let mut state = AggState::new(spec);
                                for (x,y) in ranges {
                                    if y.saturating_sub(x) > BLOCK * 2 && state.current()?.is_some() {
                                        if tree.is_empty() { tree = blocks(contexts,rows,spec)?; }
                                        interval(&tree,contexts,rows,spec,&mut state,x,y)?;
                                    } else {
                                        scan(contexts,rows,spec,&mut state,x,y)?;
                                    }
                                }
                                result = state.finish(db,spec,&[])?;
                            }
                            previous = Some((a,b));
                        }
                        result.clone()
                    } else {
                        let mut nth = match self.name.as_str() {
                            "first_value" => Some(1usize),
                            "last_value" => Some(ranges.iter().fold(0usize,|n,(x,y)| n.saturating_add(y.saturating_sub(*x)))),
                            _ => match arg(i,1)? {
                                Value::Int4(k) if k <= 0 => return Err(SqlError::new("22016","argument of nth_value must be greater than zero".to_string())),
                                Value::Int4(k) => Some(k as usize), _ => None,
                            }
                        }.unwrap_or(0);
                        let mut v = Value::Null;
                        for (x,y) in ranges {
                            if nth > 0 && nth <= y.saturating_sub(x) { v = arg(x.saturating_add(nth - 1),0)?; break; }
                            nth = nth.saturating_sub(y.saturating_sub(x));
                        }
                        v
                    }
                }
            };
            db.engine.memory.release(mark);
            db.hold(crate::memory::value_bytes(&value,0))?;
            put(&mut rows.get_mut(i).ok_or_else(scalar::bad)?.finished,self.slot,value)?;
        }
        Ok(())
    }

    fn boundary(&self, db: &Execution, rows: &[Input], peers: &[usize], i: usize,
        group: usize, edge: &Boundary, end: bool) -> Result<usize,SqlError> {
        let n = rows.len();
        let physical = self.frame.unit == "rows";
        let plus = usize::from(end);
        let current = if physical { i.saturating_add(plus) }
            else { peers.get(group.saturating_add(plus)).copied().unwrap_or(n) };
        let (after,b) = match edge {
            Boundary::Unbounded => return Ok(if end { n } else { 0 }),
            Boundary::Current => return Ok(current),
            Boundary::Offset(after,b) => (*after,b),
        };
        let offset = eval(db,b,rows.get(i).map_or(&[],|r| r.row.as_slice()),&[])?;
        let label = if end { "ending" } else { "starting" };
        if offset.is_null() {
            return Err(SqlError::new("22004",format!("frame {} offset must not be null",label)));
        }
        let zero = if b.ty == Type::Interval { types::parse_text(Type::Interval,"0 seconds")? } else { Value::Int4(0) };
        if types::compare(&offset,&zero)? == Some(Ordering::Less) {
            let msg = if self.frame.unit == "range" { "invalid preceding or following size in window function".to_string() }
                else { format!("frame {} offset must not be negative",label) };
            return Err(SqlError::new("22013",msg));
        }
        if self.frame.unit != "range" {
            let k = match offset { Value::Int8(x) => x as usize, _ => return Err(scalar::bad()) };
            let pos = if physical { i } else { group }.saturating_add(plus);
            let j = if after { pos.saturating_add(k) } else { pos.saturating_sub(k) };
            return Ok(if physical { j.min(n) } else { peers.get(j).copied().unwrap_or(n) });
        }
        // A RANGE bound is a lower/upper bound in the sorted partition.
        // NULL ordering keys only match their own peer group.
        let key = self.keys.get(self.split).ok_or_else(scalar::bad)?;
        let at = |j| rows.get(j).and_then(|r: &Input| r.keys.get(self.split)).ok_or_else(scalar::bad);
        let x = at(i)?;
        if x.is_null() { return Ok(current); }
        let add = after != key.descending;
        let target = match (x,&offset) {
            (Value::Temporal(t),Value::Temporal(d)) => Value::Temporal(if add {
                t.add(*d,db.engine.settings.zone)?
            } else { t.sub(*d,db.engine.settings.zone)? }),
            (_,Value::Int8(k)) => {
                let v = types::cast(x,key.bound.ty,Type::Int8)?;
                let a = match v { Value::Int8(a) => a, _ => return Err(scalar::bad()) };
                Value::Int8(if add { a.saturating_add(*k) } else { a.saturating_sub(*k) })
            }
            _ => types::arithmetic(if add { types::ArithmeticOp::Add } else { types::ArithmeticOp::Sub },x,&offset)?,
        };
        let (mut l,mut r) = (0usize,n);
        while l < r {
            let mid = l + (r-l)/2;
            let v = at(mid)?;
            let before = if v.is_null() { key.nulls_first } else {
                let v = if key.bound.ty == Type::Date { types::cast(v,Type::Date,Type::Timestamp)? } else { v.clone() };
                let cmp = types::compare(&v,&target)?.ok_or_else(scalar::bad)?;
                if cmp == Ordering::Equal { end } else { (cmp == Ordering::Less) != key.descending }
            };
            if before { l = mid.saturating_add(1); } else { r = mid; }
        }
        Ok(l)
    }
}

const BLOCK: usize = 32;

fn scan(contexts: &[Execution],rows: &[Input],spec: &AggSpec,state: &mut AggState,x: usize,y: usize) -> Result<(),SqlError> {
    for r in rows.get(x..y).ok_or_else(scalar::bad)? {
        let db = contexts.get(r.set).ok_or_else(scalar::bad)?;
        db.engine.check_cancel()?;
        state.step(db,spec,&r.row,&r.finished)?;
    }
    Ok(())
}

/// Build lazily for wide moving frames. The leaves summarize 32 rows
/// apiece so the index stays small even for a million-row partition.
fn blocks(contexts: &[Execution],rows: &[Input],spec: &AggSpec) -> Result<Vec<Vec<AggState>>,SqlError> {
    let mut level = Vec::new();
    for chunk in rows.chunks(BLOCK) {
        let mut state = AggState::new(spec);
        scan(contexts,chunk,spec,&mut state,0,chunk.len())?;
        level.push(state);
    }
    let mut tree = vec![level];
    while let Some(last) = tree.last() {
        if last.len() <= 1 { break; }
        let mut next = Vec::new();
        for pair in last.chunks(2) {
            let mut state = AggState::new(spec);
            for item in pair { state.merge(spec,item)?; }
            next.push(state);
        }
        tree.push(next);
    }
    Ok(tree)
}

/// Cover the aligned interior with maximal disjoint power-of-two
/// blocks. Only the two partial leaves need to read individual rows.
fn interval(tree: &[Vec<AggState>],contexts: &[Execution],rows: &[Input],spec: &AggSpec,
    state: &mut AggState,x: usize,y: usize) -> Result<(),SqlError> {
    let mut i = x.saturating_add(BLOCK - 1) / BLOCK;
    let end = y / BLOCK;
    scan(contexts,rows,spec,state,x,i.saturating_mul(BLOCK))?;
    while i < end {
        let remaining = end - i;
        let k = (63u32.saturating_sub((remaining as u64).leading_zeros())).min(i.trailing_zeros());
        let node = tree.get(k as usize).and_then(|v| v.get(i >> k)).ok_or_else(scalar::bad)?;
        state.merge(spec,node)?;
        i = i.saturating_add(1usize << k);
    }
    scan(contexts,rows,spec,state,end.saturating_mul(BLOCK),y)
}

/// EXCLUDE splits a frame into at most three disjoint intervals.
fn spans(a: usize,b: usize,lo: usize,hi: usize,i: usize,exclude: &str) -> Vec<(usize,usize)> {
    if b <= a { return Vec::new(); }
    if exclude.is_empty() { return vec![(a,b)]; }
    let next = i.saturating_add(1);
    let (x,y) = if exclude == "current" { (i,next) } else { (lo,hi) };
    let mut out = Vec::new();
    if a < x { out.push((a,x.min(b))); }
    if exclude == "ties" && a <= i && i < b { out.push((i,next)); }
    if y < b { out.push((a.max(y),b)); }
    out
}
