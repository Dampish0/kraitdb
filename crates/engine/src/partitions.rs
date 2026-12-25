//! Declarative partitioning: partition keys and bounds, the partition a row
//! belongs in, and the partitions a filter can match.
//!
//! A partitioned table keeps an ordinary storage that is always empty. Its
//! partitions are tables of their own with the same columns in the same
//! order, so a row reads alike in every one of them.
use super::*;
use sql::{PartitionBound,PartitionBy,RangeEnd,Strategy};
use bind::CmpOp;
use builtins::hash;
use store::Tid;

/// Which table a row is stored in, and where in it.
pub(super) type Spot = (u32,Tid);

/// One column or expression of a partition key.
#[derive(Clone)]
pub(super) struct KeyPart {
    /// The column, or `index::EXPR`.
    pub slot: usize,
    pub expr: Option<(sql::Expr,Bound)>,
    pub ty: Type,
}

#[derive(Clone)]
pub(super) struct Key {
    pub strategy: Strategy,
    pub parts: Vec<KeyPart>,
}

/// One column of a range partition's bound.
#[derive(Clone)]
pub(super) enum End { Min, At(Value), Max }

/// The keys that a partition holds.
#[derive(Clone)]
pub(super) enum Span {
    Default,
    List(Vec<Value>),
    Range(Vec<End>,Vec<End>),
    Hash(u32,u32),
}

/// What a table has to do with partitioning.
#[derive(Clone,Default)]
pub(super) struct Part {
    /// Set for a partitioned table.
    pub key: Option<Key>,
    /// Set for a partition: its parent and its bound.
    pub parent: Option<(u32,Span)>,
    /// The tables that it `INHERITS`, in order. None of these goes with a
    /// key or a parent.
    pub inherits: Vec<u32>,
    /// Whether tables inherit from it, or once did.
    pub heirs: bool,
    /// The columns and the constraints that it only has from its parents.
    pub handed: BTreeSet<String>,
    pub rules: BTreeSet<String>,
}

impl Part {
    pub fn plain(&self) -> bool {
        self.key.is_none() && self.parent.is_none() && self.inherits.is_empty() && !self.heirs
    }
}

/// A bound in the byte order of the key's btree operator class.
#[derive(Clone,PartialEq,Eq,PartialOrd,Ord)]
enum Edge { Min, At(Vec<u8>), Max }

enum Shape {
    Default,
    /// The values, and whether NULL is one of them.
    List(BTreeSet<Vec<u8>>,bool),
    Range(Vec<Edge>,Vec<Edge>),
    Hash(u64,u64),
}

/// A partitioned table made ready to look rows up in. Partitions are in
/// bound order, the default one last.
pub(super) struct Node {
    pub name: String,
    key: Key,
    parts: Vec<(u32,Shape)>,
}

fn encoded(ty: Type, v: &Value) -> Result<Vec<u8>,SqlError> {
    btree::encode(&[btree::Column::new(ty,false)],&[v.clone()])
}

fn edges(key: &Key, ends: &[End]) -> Result<Vec<Edge>,SqlError> {
    key.parts.iter().zip(ends).map(|(p,e)| Ok(match e {
        End::Min => Edge::Min,
        End::Max => Edge::Max,
        End::At(v) => Edge::At(encoded(p.ty,v)?),
    })).collect()
}

/// The first column in which two range bounds differ.
fn differ(a: &[Edge], b: &[Edge]) -> Option<usize> { a.iter().zip(b).position(|(a,b)| a != b) }

/// Where a column of a range's lower or upper bound is in the statement.
fn bound_position(bound: &PartitionBound, column: usize, lower: bool) -> usize {
    match bound {
        PartitionBound::Range(from,to,_) => (if lower { from } else { to }).get(column).map_or(0,|e| e.position()),
        _ => bound.position(),
    }
}

fn shape(key: &Key, span: &Span) -> Result<Shape,SqlError> {
    Ok(match span {
        Span::Default => Shape::Default,
        Span::Hash(m,r) => Shape::Hash(u64::from(*m),u64::from(*r)),
        Span::Range(a,b) => Shape::Range(edges(key,a)?,edges(key,b)?),
        Span::List(values) => {
            let ty = key.parts.first().ok_or_else(no_transaction)?.ty;
            let mut set = BTreeSet::new();
            let mut null = false;
            for v in values {
                if v.is_null() { null = true; } else { set.insert(encoded(ty,v)?); }
            }
            Shape::List(set,null)
        }
    })
}

/// PostgreSQL's `HASH_PARTITION_SEED`.
const SEED: u64 = 0x7A5B_2236_7996_DCFD;

/// The value's hash as PostgreSQL's extended hash function gives it, for the
/// types whose binary form is the same here. Others hash their sort key.
fn hashed(ty: Type, v: &Value) -> Result<u64,SqlError> {
    Ok(match v {
        Value::Bool(b) => hash::lookup3_seeded(&i32::from(*b).to_le_bytes(),SEED),
        Value::Int2(n) => hash::lookup3_seeded(&i32::from(*n).to_le_bytes(),SEED),
        Value::Int4(n) => hash::lookup3_seeded(&n.to_le_bytes(),SEED),
        Value::Int8(n) => hash::lookup3_seeded(&hash::fold(*n),SEED),
        Value::Text(s) => hash::lookup3_seeded(s.as_bytes(),SEED),
        Value::Bpchar(s) => hash::lookup3_seeded(s.trim_end_matches(' ').as_bytes(),SEED),
        Value::Bytea(b) => hash::lookup3_seeded(b,SEED),
        other => hash::lookup3_seeded(&encoded(ty,other)?,SEED),
    })
}

fn combine(a: u64, b: u64) -> u64 {
    a ^ b.wrapping_add(0x49a0_f4dd_15e5_a8e3).wrapping_add(a.wrapping_shl(54)).wrapping_add(a.wrapping_shr(7))
}

fn matches_hash(key: &Key, values: &[Value], modulus: u64, remainder: u64) -> Result<bool,SqlError> {
    let mut all = 0u64;
    for (p,v) in key.parts.iter().zip(values) {
        if !v.is_null() { all = combine(all,hashed(p.ty,v)?); }
    }
    Ok(all.checked_rem(modulus) == Some(remainder))
}

impl Key {
    /// The row's partition key.
    pub fn values(&self, db: &Engine, row: &[Value]) -> Result<Row,SqlError> {
        self.parts.iter().map(|p| match &p.expr {
            Some((_,b)) => eval(&Execution::new(db),b,row,&[]),
            None => row.get(p.slot).cloned().ok_or_else(no_transaction),
        }).collect()
    }

    /// Every column the key reads.
    pub fn columns(&self) -> BTreeSet<usize> {
        let mut all = BTreeSet::new();
        for p in &self.parts {
            match &p.expr { Some((_,b)) => all.extend(constraints::references(b)), None => { all.insert(p.slot); } }
        }
        all
    }
}

impl Node {
    fn new(t: &Table, key: &Key, children: &[&Table]) -> Result<Node,SqlError> {
        let mut parts = Vec::new();
        for c in children {
            if let Some((_,span)) = &c.part.parent { parts.push((c.oid,shape(key,span)?)); }
        }
        Ok(Node { name:t.name.clone(),key:key.clone(),parts })
    }

    /// The partition for a key.
    fn pick(&self, values: &[Value]) -> Result<Option<u32>,SqlError> {
        let mut default = None;
        if self.key.strategy == Strategy::Range {
            let mut row = Vec::new();
            for (p,v) in self.key.parts.iter().zip(values) {
                if v.is_null() { return Ok(self.parts.iter().find(|p| matches!(p.1,Shape::Default)).map(|p| p.0)); }
                row.push(Edge::At(encoded(p.ty,v)?));
            }
            // The last partition that begins at or before the row.
            let ranges = self.parts.iter().filter(|p| matches!(p.1,Shape::Range(..))).count();
            let (mut lo,mut hi) = (0usize,ranges);
            while lo < hi {
                let mid = lo.midpoint(hi);
                let begins = match self.parts.get(mid) { Some((_,Shape::Range(from,_))) => *from <= row, _ => false };
                if begins { lo = mid.saturating_add(1); } else { hi = mid; }
            }
            if let Some((oid,Shape::Range(_,to))) = lo.checked_sub(1).and_then(|i| self.parts.get(i)) {
                if row < *to { return Ok(Some(*oid)); }
            }
        }
        let first = match (self.key.strategy,self.key.parts.first(),values.first()) {
            (Strategy::List,Some(p),Some(v)) if !v.is_null() => Some(encoded(p.ty,v)?),
            _ => None,
        };
        for (oid,shape) in &self.parts {
            let found = match shape {
                Shape::Default => { default = Some(*oid); false }
                Shape::List(set,null) => first.as_ref().map_or(*null,|v| set.contains(v)),
                Shape::Hash(m,r) => matches_hash(&self.key,values,*m,*r)?,
                Shape::Range(..) => false,
            };
            if found { return Ok(Some(*oid)); }
        }
        Ok(default)
    }

    /// The partition a row belongs in, if there is one.
    pub fn find(&self, db: &Engine, row: &[Value]) -> Result<Option<u32>,SqlError> {
        self.pick(&self.key.values(db,row)?)
    }

    /// The error for a row that no partition holds.
    pub fn homeless(&self, db: &Engine, t: &Table, row: &[Value], shown: bool) -> Result<SqlError,SqlError> {
        let e = SqlError::new("23514",format!("no partition of relation \"{}\" found for row",t.name))
            .with_constraint(db.space_name(t.schema),&t.name,"");
        if !shown { return Ok(e); }
        let values: Vec<_> = self.key.values(db,row)?.iter().map(|v| db.settings.format(v).unwrap_or_else(|| "null".to_string())).collect();
        Ok(e.with_detail(format!("Partition key of the failing row contains ({}) = ({}).",key_columns(db,t,&self.key).join(", "),values.join(", "))))
    }

    /// The partitions in which rows that pass every one of `tests` can be.
    fn prune(&self, engine: &Execution, tests: &[&Bound]) -> Result<Vec<u32>,SqlError> {
        // What the tests say of each key column: comparisons with constants,
        // and lists of the only values it can have.
        let mut known: Vec<(Vec<(CmpOp,Vec<u8>)>,Option<Vec<Value>>)> = Vec::new();
        for (n,p) in self.key.parts.iter().enumerate() {
            let mut limits = Vec::new();
            let mut only: Option<Vec<Value>> = None;
            for b in tests {
                match &b.kind {
                    Kind::IsNull { operand, negated: false } if self.is_key(n,operand) => only = Some(vec![Value::Null]),
                    Kind::InList { tests, negated: false, .. } => {
                        let mut list = Vec::new();
                        for t in crate::in_list::tests(engine,tests).iter().flat_map(|t| t.iter()) {
                            match self.compared(engine,n,p.ty,t) {
                                Some((CmpOp::Eq,v)) => list.push(v),
                                _ => { list.clear(); break; }
                            }
                        }
                        if !list.is_empty() && only.is_none() { only = Some(list); }
                    }
                    _ => match self.compared(engine,n,p.ty,b) {
                        // A comparison with NULL holds for no row.
                        Some((_,v)) if v.is_null() => return Ok(Vec::new()),
                        Some((CmpOp::Eq,v)) => only = Some(vec![v]),
                        Some((CmpOp::NotEq,_)) | None => {}
                        Some((op,v)) => limits.push((op,encoded(p.ty,&v)?)),
                    },
                }
            }
            known.push((limits,only));
        }
        // With a value for the whole key, look the partitions up.
        if let [(_,Some(list))] = known.as_slice() {
            let mut found = BTreeSet::new();
            for v in list { found.extend(self.pick(std::slice::from_ref(v))?); }
            return Ok(self.parts.iter().map(|p| p.0).filter(|p| found.contains(p)).collect());
        }
        if known.iter().all(|k| k.1.as_ref().map_or(false,|l| l.len() == 1)) {
            let row: Row = known.iter().filter_map(|k| k.1.as_ref().and_then(|l| l.first()).cloned()).collect();
            return Ok(self.pick(&row)?.into_iter().collect());
        }
        let mut kept = Vec::new();
        for (oid,shape) in &self.parts {
            let possible = match (shape,known.first()) {
                (Shape::List(set,_),Some((limits,_))) if !limits.is_empty() =>
                    set.iter().any(|v| limits.iter().all(|(op,x)| holds(*op,v.cmp(x)))),
                (Shape::Range(from,to),Some((limits,only))) => {
                    let single = self.key.parts.len() == 1;
                    let ty = self.key.parts.first().ok_or_else(no_transaction)?.ty;
                    let mut possible = within(from,to,single,limits);
                    if let Some(list) = only {
                        let mut any = false;
                        for v in list.iter().filter(|v| !v.is_null()) {
                            any = any || within(from,to,single,&[(CmpOp::Eq,encoded(ty,v)?)]);
                        }
                        possible = possible && any;
                    }
                    possible
                }
                _ => true,
            };
            if possible { kept.push(*oid); }
        }
        Ok(kept)
    }

    fn is_key(&self, n: usize, b: &Bound) -> bool {
        self.key.parts.get(n).map_or(false,|p| match &p.expr {
            Some((_,e)) => e == b,
            None => access::column(b) == Some(p.slot),
        })
    }

    /// `key op constant`, whichever side the constant is on.
    fn compared(&self, engine: &Execution, n: usize, ty: Type, b: &Bound) -> Option<(CmpOp,Value)> {
        use CmpOp::*;
        let Kind::Cmp(op,x,y) = &b.kind else { return None; };
        if self.is_key(n,x) { return Some((*op,access::literal(engine,y,ty)?)); }
        if !self.is_key(n,y) { return None; }
        let op = match op { Lt => Gt, Gt => Lt, LtEq => GtEq, GtEq => LtEq, other => *other };
        Some((op,access::literal(engine,x,ty)?))
    }
}

/// Where the rows that a statement writes through one table may go.
pub(super) struct Router {
    /// The table, and the partitioned tables from it down.
    start: u32,
    nodes: BTreeMap<u32,Node>,
    /// What holds for every row of the table, if it is itself a partition.
    fences: Vec<(Node,u32)>,
}

impl Router {
    pub fn partitioned(&self) -> bool { !self.nodes.is_empty() }

    /// Whether the table's own bounds, if any, admit the row.
    pub fn admits(&self, db: &Engine, row: &[Value]) -> Result<bool,SqlError> {
        for (node,part) in &self.fences {
            if node.find(db,row)? != Some(*part) { return Ok(false); }
        }
        Ok(true)
    }

    /// The table to store the row in, or the last one on the way there
    /// that has no partition for it.
    fn descend(&self, db: &Engine, row: &[Value]) -> Result<(u32,Option<&Node>),SqlError> {
        let mut at = self.start;
        while let Some(node) = self.nodes.get(&at) {
            match node.find(db,row)? { Some(next) => at = next, None => return Ok((at,Some(node))) }
        }
        Ok((at,None))
    }

    /// Whether the row belongs in the partition `leaf`.
    pub fn keeps(&self, db: &Engine, leaf: u32, row: &[Value]) -> Result<bool,SqlError> {
        let (at,lost) = self.descend(db,row)?;
        Ok(at == leaf && lost.is_none() && self.admits(db,row)?)
    }

    /// The table to store the row in.
    pub fn home(&self, db: &Engine, row: &[Value], visible: &Visibility) -> Result<u32,SqlError> {
        if !self.admits(db,row)? { return Err(db.outside(db.trigger_table(self.start)?,row,visible)); }
        let (at,lost) = self.descend(db,row)?;
        let Some(node) = lost else { return Ok(at); };
        let shown = visible.key(&node.key.columns().into_iter().collect::<Vec<_>>());
        Err(node.homeless(db,db.trigger_table(at)?,row,shown)?)
    }
}

fn holds(op: CmpOp, order: Ordering) -> bool {
    match op {
        CmpOp::Eq => order.is_eq(),
        CmpOp::NotEq => order.is_ne(),
        CmpOp::Lt => order.is_lt(),
        CmpOp::LtEq => order.is_le(),
        CmpOp::Gt => order.is_gt(),
        CmpOp::GtEq => order.is_ge(),
    }
}

/// Whether a range partition's first key column can pass every limit.
fn within(from: &[Edge], to: &[Edge], single: bool, limits: &[(CmpOp,Vec<u8>)]) -> bool {
    let (Some(low),Some(high)) = (from.first(),to.first()) else { return true; };
    limits.iter().all(|(op,v)| {
        let v = Edge::At(v.clone());
        // The upper bound of a single column is not in the partition.
        let below = if single { v < *high } else { v <= *high };
        match op {
            CmpOp::Lt => *low < v,
            CmpOp::LtEq => *low <= v,
            CmpOp::Gt | CmpOp::GtEq => below,
            CmpOp::Eq => *low <= v && below,
            CmpOp::NotEq => true,
        }
    })
}

/// The key's columns and expressions as SQL.
fn key_columns(db: &Engine, t: &Table, key: &Key) -> Vec<String> {
    key.parts.iter().map(|p| match &p.expr {
        Some((e,_)) => system::wrapped(db,t,e,false),
        None => t.columns.get(p.slot).map(|c| system::quote(&c.name)).unwrap_or_default(),
    }).collect()
}

/// The row of `pg_partitioned_table`.
pub(super) fn describe(db: &Engine, rows: &mut system::Rows, t: &Table, key: &Key) {
    let id = |n: u32| Value::Int8(i64::from(n));
    let vector = |ty: Type,all: Vec<String>| types::parse_text(Type::Array(ty.oid()),&format!("{{{}}}",all.join(",")))
        .unwrap_or(Value::Null);
    let word = match key.strategy { Strategy::Range => "r", Strategy::List => "l", Strategy::Hash => "h" };
    let default = db.partitions(t).into_iter().find(|c| matches!(c.part.parent,Some((_,Span::Default)))).map_or(0,|c| c.oid);
    let slots = key.parts.iter().map(|p| if p.expr.is_some() { "0".to_string() } else { p.slot.saturating_add(1).to_string() }).collect();
    let exprs: Vec<_> = key.parts.iter().filter_map(|p| p.expr.as_ref()).filter_map(|e| system::part(db,t,&e.0)).collect();
    rows.push(&[("partrelid",id(t.oid)),("partstrat",Value::Text(word.to_string())),
        ("partnatts",Value::Int4(i32::try_from(key.parts.len()).unwrap_or(0))),("partdefid",id(default)),
        ("partattrs",vector(Type::Int2,slots)),
        ("partclass",vector(Type::Int8,key.parts.iter().map(|p| system::relations::opclass(p.ty).to_string()).collect())),
        ("partcollation",vector(Type::Int8,key.parts.iter().map(|p| if p.ty.is_text() { "100".to_string() } else { "0".to_string() }).collect())),
        ("partexprs",if exprs.is_empty() { Value::Null } else { Value::Text(exprs.join(", ")) })]);
}

/// What `pg_get_partkeydef` shows.
pub(super) fn key_text(db: &Engine, t: &Table, key: &Key) -> String {
    let word = match key.strategy { Strategy::Range => "RANGE", Strategy::List => "LIST", Strategy::Hash => "HASH" };
    format!("{} ({})",word,key_columns(db,t,key).join(", "))
}

fn literal_text(db: &Engine, v: &Value) -> String {
    let Some(text) = db.settings.format(v) else { return "NULL".to_string(); };
    match v {
        Value::Int2(_) | Value::Int4(_) | Value::Int8(_) | Value::Number(_) | Value::Float8(_) if !text.starts_with('-') &&
            text.bytes().all(|b| b.is_ascii_digit() || b == b'.') => text,
        Value::Bool(b) => b.to_string(),
        _ => format!("'{}'",text.replace('\'',"''")),
    }
}

/// What `pg_get_expr(relpartbound, oid)` shows.
pub(super) fn span_text(db: &Engine, span: &Span) -> String {
    let ends = |list: &[End]| list.iter().map(|e| match e {
        End::Min => "MINVALUE".to_string(), End::Max => "MAXVALUE".to_string(), End::At(v) => literal_text(db,v),
    }).collect::<Vec<_>>().join(", ");
    match span {
        Span::Default => "DEFAULT".to_string(),
        Span::List(list) => format!("FOR VALUES IN ({})",list.iter().map(|v| literal_text(db,v)).collect::<Vec<_>>().join(", ")),
        Span::Range(a,b) => format!("FOR VALUES FROM ({}) TO ({})",ends(a),ends(b)),
        Span::Hash(m,r) => format!("FOR VALUES WITH (modulus {}, remainder {})",m,r),
    }
}

/// Conditions as PostgreSQL shows a list of them.
fn list_text(all: &[String], word: &str) -> String {
    if all.len() == 1 { all.concat() } else { format!("({})",all.join(word)) }
}

/// A constant with the cast PostgreSQL shows for all but integers.
fn typed_text(db: &Engine, ty: Type, v: &Value) -> String {
    let text = literal_text(db,v);
    match v {
        Value::Int4(_) | Value::Bool(_) | Value::Null => text,
        Value::Int2(_) | Value::Int8(_) => format!("'{}'::{}",text.trim_matches('\''),ty.name()),
        _ => format!("{}::{}",text,ty.name()),
    }
}

/// `lower`: the keys at or above the bound; otherwise those below it.
fn side_text(db: &Engine, names: &[String], parts: &[KeyPart], ends: &[End], lower: bool) -> Option<String> {
    let mut arms = Vec::new();
    let mut equal: Vec<String> = Vec::new();
    for (i,((name,p),e)) in names.iter().zip(parts).zip(ends).enumerate() {
        let End::At(v) = e else { break; };
        let v = typed_text(db,p.ty,v);
        let last = i.saturating_add(1) == ends.len() || !matches!(ends.get(i.saturating_add(1)),Some(End::At(_)));
        // After MAXVALUE below, or MINVALUE above, the bound's own key is in.
        let rest = ends.get(i.saturating_add(1));
        let op = match (lower,last,rest) {
            (true,true,None | Some(End::Min)) => ">=",
            (false,true,Some(End::Max)) => "<=",
            (true,_,_) => ">",
            (false,_,_) => "<",
        };
        let mut arm = equal.clone();
        arm.push(format!("({} {} {})",name,op,v));
        arms.push(if arm.len() == 1 { arm.concat() } else { format!("({})",arm.join(" AND ")) });
        if last { break; }
        equal.push(format!("({} = {})",name,v));
    }
    match arms.len() { 0 => None, 1 => Some(arms.concat()), _ => Some(format!("({})",arms.join(" OR "))) }
}

impl Engine {
    /// The partitions of a table, in bound order with the default one last.
    pub(super) fn partitions(&self, t: &Table) -> Vec<&Table> {
        let Some(key) = &t.part.key else { return Vec::new(); };
        let mut found: Vec<((u8,Vec<Edge>,u64),&Table)> = Vec::new();
        for c in self.tables.parts_of(t.oid) {
            let Some((_,span)) = &c.part.parent else { continue; };
            let rank = match shape(key,span) {
                Ok(Shape::Range(from,_)) => (0,from,0),
                Ok(Shape::Hash(m,r)) => (0,vec![],m.saturating_mul(1 << 32).saturating_add(r)),
                Ok(Shape::List(set,_)) => (0,vec![set.into_iter().next().map_or(Edge::Max,Edge::At)],0),
                _ => (1,Vec::new(),0),
            };
            found.push((rank,c));
        }
        found.sort_by(|a,b| a.0.cmp(&b.0));
        found.into_iter().map(|f| f.1).collect()
    }

    /// The table and everything under it, parents before their partitions.
    pub(super) fn tree<'a>(&'a self, t: &'a Table) -> Vec<&'a Table> {
        let mut all = Vec::new();
        let mut work = vec![t];
        while let Some(t) = work.pop() {
            all.push(t);
            let mut next = self.partitions(t);
            next.reverse();
            work.extend(next);
        }
        all
    }

    /// The tables that hold the rows of `t`: itself, unless it is partitioned.
    pub(super) fn leaves<'a>(&'a self, t: &'a Table) -> Vec<&'a Table> {
        if t.part.key.is_none() { return vec![t]; }
        self.tree(t).into_iter().filter(|t| t.part.key.is_none()).collect()
    }

    /// The partitioned tables above `t`, the nearest first.
    pub(super) fn above(&self, t: &Table) -> Vec<&Table> {
        let mut all: Vec<&Table> = Vec::new();
        let mut next = t.part.parent.as_ref().map(|p| p.0);
        while let Some(parent) = next.and_then(|oid| self.tables.of(oid)) {
            next = parent.part.parent.as_ref().map(|p| p.0);
            all.push(parent);
        }
        all
    }

    /// The parent of a partition or of a partition's index.
    pub(super) fn up(&self, oid: u32) -> Option<u32> {
        for t in self.tables.values() {
            if t.oid == oid { return t.part.parent.as_ref().map(|p| p.0); }
            if let Some(x) = t.indexes.iter().find(|x| x.oid == oid) {
                let name = x.extra.parent.as_ref()?;
                return self.parent(t)?.indexes.iter().find(|p| &p.spec.name == name).map(|p| p.oid);
            }
        }
        None
    }

    /// Whether a relation is partitioned; `None` when there is none.
    fn divided(&self, oid: u32) -> Option<bool> {
        self.tables.holder(oid).map(|t| t.part.key.is_some())
    }

    /// What `pg_partition_ancestors` lists: `oid` first, the root last.
    pub(super) fn lineage(&self, oid: u32) -> Vec<u32> {
        if self.divided(oid) != Some(true) && self.up(oid).is_none() { return Vec::new(); }
        std::iter::successors(Some(oid),|&o| self.up(o)).collect()
    }

    /// What `pg_partition_tree` lists: relation, parent, leaf, level.
    pub(super) fn offspring(&self, oid: u32) -> Vec<(u32,Option<u32>,bool,i32)> {
        if self.lineage(oid).is_empty() { return Vec::new(); }
        let mut links: Vec<(u32,u32)> = Vec::new();
        for t in self.tables.values().filter(|t| t.part.parent.is_some()) {
            links.extend(self.up(t.oid).map(|p| (t.oid,p)));
            for x in &t.indexes { links.extend(self.up(x.oid).map(|p| (x.oid,p))); }
        }
        links.sort_unstable();
        let mut all = vec![(oid,self.up(oid),self.divided(oid) != Some(true),0)];
        let mut layer = vec![oid];
        let mut level = 0i32;
        while !layer.is_empty() {
            level = level.saturating_add(1);
            let mut next = Vec::new();
            for parent in layer {
                for &(child,_) in links.iter().filter(|l| l.1 == parent) {
                    all.push((child,Some(parent),self.divided(child) != Some(true),level));
                    next.push(child);
                }
            }
            layer = next;
        }
        all
    }

    /// Whether every partition has its part of this index.
    pub(super) fn index_whole(&self, t: &Table, x: &index::Index) -> bool {
        t.part.key.is_none() || self.partitions(t).into_iter().all(|c|
            c.indexes.iter().any(|i| i.extra.parent.as_ref() == Some(&x.spec.name) && self.index_whole(c,i)))
    }

    pub(super) fn node(&self, t: &Table) -> Result<Node,SqlError> {
        Node::new(t,t.part.key.as_ref().ok_or_else(no_transaction)?,&self.partitions(t))
    }

    /// The tables under a partitioned table that can hold rows passing `filter`.
    pub(super) fn matching<'a>(&'a self, engine: &Execution, t: &'a Table, filter: Option<&Bound>) -> Result<Vec<&'a Table>,SqlError> {
        let tests = access::terms(filter);
        let mut all = Vec::new();
        let mut work = vec![t];
        while let Some(t) = work.pop() {
            if t.part.key.is_none() { all.push(t); continue; }
            let kept = self.node(t)?.prune(engine,&tests)?;
            let mut next: Vec<_> = self.partitions(t).into_iter().filter(|c| kept.contains(&c.oid)).collect();
            next.reverse();
            work.extend(next);
        }
        Ok(all)
    }

    /// The bounds a row stored in `t` must be within: every partitioned
    /// table above it, with the partition of it that `t` is or is under.
    pub(super) fn fences(&self, t: &Table) -> Result<Vec<(Node,u32)>,SqlError> {
        let mut all = Vec::new();
        let mut inner = t.oid;
        for parent in self.above(t) {
            all.push((self.node(parent)?,inner));
            inner = parent.oid;
        }
        Ok(all)
    }

    /// What writes to `t` need to know, unless it has nothing to do with partitions.
    pub(super) fn router(&self, t: &Table) -> Result<Option<Router>,SqlError> {
        if t.part.key.is_none() && t.part.parent.is_none() { return Ok(None); }
        let mut nodes = BTreeMap::new();
        for p in self.tree(t) {
            if p.part.key.is_some() { nodes.insert(p.oid,self.node(p)?); }
        }
        Ok(Some(Router { start:t.oid,nodes,fences:self.fences(t)? }))
    }

    /// The index of `leaf` that belongs to the index `name` of `t`, a table above it.
    pub(super) fn descended<'a>(&self, t: &Table, name: &str, leaf: &'a Table) -> Option<&'a index::Index> {
        let mut name = name.to_string();
        let between: Vec<_> = self.above(leaf).into_iter().take_while(|p| p.oid != t.oid).collect();
        let below = |t: &Table, name: &str| t.indexes.iter().position(|x| x.extra.parent.as_deref() == Some(name));
        for p in between.into_iter().rev() { name = p.indexes.get(below(p,&name)?)?.spec.name.clone(); }
        leaf.indexes.get(below(leaf,&name)?)
    }

    /// Every table with rows that writing `t` can change or show.
    pub(super) fn family(&self, t: &Table) -> Vec<u32> {
        if t.part.plain() { return vec![t.oid]; }
        let mut all: Vec<u32> = self.below(t,false).into_iter().chain(self.above(t)).map(|t| t.oid).collect();
        // A child may have other parents.
        for oid in all.clone() {
            if let Ok(t) = self.trigger_table(oid) { all.extend(self.ancestors(t)); }
        }
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The error for a row that is not the partition's.
    pub(super) fn outside(&self, t: &Table, row: &[Value], visible: &Visibility) -> SqlError {
        visible.failure(SqlError::new("23514",format!("new row for relation \"{}\" violates partition constraint",t.name))
            .with_constraint(self.space_name(t.schema),&t.name,""),t,row)
    }

    pub(super) fn bind_key(&self, t: &Table, by: &PartitionBy) -> Result<Key,SqlError> {
        if by.strategy == Strategy::List && by.keys.len() > 1 {
            return Err(SqlError::new("42P17","cannot use \"list\" partition strategy with more than one column".to_string()));
        }
        if by.keys.len() > 32 {
            return Err(SqlError::at("54011","cannot partition using more than 32 columns".to_string(),by.position));
        }
        let mut parts = Vec::new();
        for (e,_) in &by.keys {
            let part = if let ExprKind::Column { name, table: None } = &e.kind {
                if crate::system_columns::is_name(name) {
                    return Err(SqlError::at("42P17",format!("cannot use system column \"{}\" in partition key",name),e.position));
                }
                let slot = t.column_index(name).ok_or_else(|| SqlError::at("42703",
                    format!("column \"{}\" named in partition key does not exist",name),e.position))?;
                KeyPart { slot,expr:None,ty:t.columns.get(slot).ok_or_else(no_transaction)?.ty }
            } else {
                let found = self.settled(t,e,"partition key expression").map_err(|e| {
                    // PostgreSQL gives no position within a key's expression.
                    let mut e = SqlError { position:None,..e };
                    if e.message.contains("not allowed in partition key") {
                        e.message.push('s');
                        e.hint = Some(String::new());
                    }
                    e
                })?;
                if constraints::references(&found.1).is_empty() {
                    return Err(SqlError::new("42P17","cannot use constant expression as partition key".to_string()));
                }
                let ty = found.1.ty;
                KeyPart { slot:index::EXPR,expr:Some(found),ty }
            };
            if matches!(part.ty,Type::Json | Type::JsonPath | Type::Xid | Type::Xml) || part.ty.geo().is_some() {
                let method = if by.strategy == Strategy::Hash { "hash" } else { "btree" };
                let mut e = SqlError::new("42704",format!("data type {} has no default operator class for access method \"{}\"",part.ty.name(),method));
                e.hint = Some(format!("You must specify a {} operator class or define a default {} operator class for the data type.",method,method));
                return Err(e);
            }
            parts.push(part);
        }
        let key = Key { strategy:by.strategy,parts };
        for (p,(_,at)) in key.parts.iter().zip(&by.keys) {
            let mut slots = p.expr.as_ref().map(|x| constraints::references(&x.1)).unwrap_or_default();
            slots.insert(p.slot);
            if let Some(c) = slots.iter().filter_map(|&i| t.columns.get(i)).find(|c| c.generated.is_some()) {
                return Err(SqlError::at("42P17","cannot use generated column in partition key".to_string(),*at)
                    .with_detail(format!("Column \"{}\" is a generated column.",c.name)));
            }
        }
        Ok(key)
    }

    /// A constant of a bound, as a value of the key's type.
    fn bound_value(&self, t: &Table, p: &KeyPart, e: &sql::Expr) -> Result<Value,SqlError> {
        let like = t.columns.get(p.slot);
        let c = ColumnDef { collation:0,physical:Default::default(),domain:0,dimensions:0,generated:None,identity:None,small:like.map_or(false,|c| c.small),
            name:like.map_or("expr".to_string(),|c| c.name.clone()),ty:p.ty,max_length:like.and_then(|c| c.max_length),
            not_null:false,default:Some(e.clone()) };
        let mut c = c;
        if let Some(e) = &mut c.default { self.pin_casts(e); }
        let named = |mut e: SqlError| {
            e.message = e.message.replace("DEFAULT expression","partition bound expression");
            if e.code == codes::DATATYPE_MISMATCH && e.message.starts_with("column ") {
                e.message = format!("specified value cannot be cast to type {} for column \"{}\"",p.ty.name(),c.name);
            }
            e
        };
        let bound = self.column_default(&c).map_err(named)?;
        let mut v = eval(&Execution::new(self),&bound,&[],&[]).map_err(named)?;
        apply_modifier(&mut v,c.max_length)?;
        Ok(v)
    }

    fn bound_ends(&self, t: &Table, key: &Key, list: &[RangeEnd], word: &str) -> Result<Vec<End>,SqlError> {
        if list.len() != key.parts.len() {
            return Err(SqlError::new("42P16",format!("{} must specify exactly one value per partitioning column",word)));
        }
        let mut ends: Vec<End> = Vec::new();
        for (p,e) in key.parts.iter().zip(list) {
            let end = match e {
                RangeEnd::Min(_) => End::Min,
                RangeEnd::Max(_) => End::Max,
                RangeEnd::Value(e) => match self.bound_value(t,p,e)? {
                    Value::Null => return Err(SqlError::new("42P17","cannot specify NULL in range bound".to_string())),
                    v => End::At(v),
                },
            };
            match (ends.last(),&end) {
                (Some(End::Min),End::Min) | (Some(End::Max),End::Max) | (Some(End::At(_)) | None,_) => {}
                (Some(End::Min),_) => return Err(SqlError::at("42804","every bound following MINVALUE must also be MINVALUE".to_string(),e.position())),
                (Some(End::Max),_) => return Err(SqlError::at("42804","every bound following MAXVALUE must also be MAXVALUE".to_string(),e.position())),
            }
            ends.push(end);
        }
        Ok(ends)
    }

    /// Check a new partition's bound against the parent's key and its other
    /// partitions.
    pub(super) fn bind_span(&self, t: &Table, bound: &PartitionBound, name: &str) -> Result<Span,SqlError> {
        let key = t.part.key.as_ref().ok_or_else(no_transaction)?;
        let word = match key.strategy { Strategy::Range => "range", Strategy::List => "list", Strategy::Hash => "hash" };
        let span = match (key.strategy,bound) {
            (Strategy::Hash,PartitionBound::Default(_)) =>
                return Err(SqlError::new("42P16","a hash-partitioned table may not have a default partition".to_string())),
            (_,PartitionBound::Default(_)) => Span::Default,
            (Strategy::Hash,PartitionBound::Hash(m,r,_)) => {
                let modulus = u32::try_from(*m).ok().filter(|m| *m > 0).ok_or_else(||
                    SqlError::new("42P16","modulus for hash partition must be an integer value greater than zero".to_string()))?;
                let remainder = u32::try_from(*r).map_err(|_|
                    SqlError::new("42P16","remainder for hash partition must be an integer value greater than or equal to zero".to_string()))?;
                if remainder >= modulus {
                    return Err(SqlError::new("42P16","remainder for hash partition must be less than modulus".to_string()));
                }
                Span::Hash(modulus,remainder)
            }
            (Strategy::List,PartitionBound::List(list,_)) => {
                let p = key.parts.first().ok_or_else(no_transaction)?;
                let mut values: Vec<Value> = Vec::new();
                let mut seen = BTreeSet::new();
                for e in list {
                    let v = self.bound_value(t,p,e)?;
                    let id = if v.is_null() { None } else { Some(encoded(p.ty,&v)?) };
                    if seen.insert(id) { values.push(v); }
                }
                Span::List(values)
            }
            (Strategy::Range,PartitionBound::Range(from,to,_)) =>
                Span::Range(self.bound_ends(t,key,from,"FROM")?,self.bound_ends(t,key,to,"TO")?),
            _ => return Err(SqlError::at("42P16",format!("invalid bound specification for a {} partition",word),bound.position())),
        };
        let new = shape(key,&span)?;
        if let (Shape::Range(from,to),Span::Range(a,b)) = (&new,&span) {
            if from >= to {
                let show = |e: &[End]| span_text(self,&Span::Range(e.to_vec(),Vec::new()))
                    .trim_start_matches("FOR VALUES FROM ").trim_end_matches(" TO ()").to_string();
                let last = b.len().saturating_sub(1);
                let at = bound_position(bound,differ(from,to).unwrap_or(last),true);
                return Err(SqlError::at("42P17",format!("empty range bound specified for partition \"{}\"",name),at)
                    .with_detail(format!("Specified lower bound {} is greater than or equal to upper bound {}.",show(a),show(b))));
            }
        }
        let children = self.partitions(t);
        if let Span::Hash(modulus,_) = &span {
            // Every modulus must divide the next larger one.
            let mut all: Vec<(u32,&str)> = children.iter().filter_map(|c| match &c.part.parent {
                Some((_,Span::Hash(m,_))) => Some((*m,c.name.as_str())),
                _ => None,
            }).collect();
            all.sort_by_key(|m| m.0);
            let wrong = |detail: String| Err(SqlError::new("42P17","every hash partition modulus must be a factor of the next larger modulus".to_string())
                .with_detail(detail));
            if let Some((m,n)) = all.iter().rev().find(|m| m.0 <= *modulus) {
                if modulus.checked_rem(*m) != Some(0) {
                    return wrong(format!("The new modulus {} is not divisible by {}, the modulus of existing partition \"{}\".",modulus,m,n));
                }
            }
            if let Some((m,n)) = all.iter().find(|m| m.0 >= *modulus) {
                if m.checked_rem(*modulus) != Some(0) {
                    return wrong(format!("The new modulus {} is not a factor of {}, the modulus of existing partition \"{}\".",modulus,m,n));
                }
            }
        }
        for c in children {
            let Some((_,old)) = &c.part.parent else { continue; };
            let mut at = bound.position();
            let overlaps = match (&new,shape(key,old)?) {
                (Shape::Default,Shape::Default) =>
                    return Err(SqlError::at("42P17",format!("partition \"{}\" conflicts with existing default partition \"{}\"",name,c.name),at)),
                (Shape::List(..),Shape::List(b,null)) => {
                    let mut found = false;
                    if let (PartitionBound::List(list,_),Some(p)) = (bound,key.parts.first()) {
                        for e in list {
                            let v = self.bound_value(t,p,e)?;
                            if if v.is_null() { null } else { b.contains(&encoded(p.ty,&v)?) } { found = true; at = e.position; break; }
                        }
                    }
                    found
                }
                // The error is at the first column that tells the new bound
                // from the lower end of the old one.
                (Shape::Range(a,b),Shape::Range(x,y)) => {
                    let low = *a >= x;
                    at = bound_position(bound,differ(if low { a } else { b },&x).unwrap_or(0),low);
                    *a < y && x < *b
                }
                (Shape::Hash(m,r),Shape::Hash(n,s)) => {
                    let small = (*m).min(n);
                    r.checked_rem(small) == s.checked_rem(small)
                }
                _ => false,
            };
            if overlaps {
                return Err(SqlError::at("42P17",format!("partition \"{}\" would overlap partition \"{}\"",name,c.name),at));
            }
        }
        Ok(span)
    }

    /// Refuse a new partition for rows the default partition already has.
    /// `t` is the parent as it is without the new partition.
    pub(super) fn guard_default(&self, t: &Table, span: &Span) -> Result<(),SqlError> {
        let key = t.part.key.as_ref().ok_or_else(no_transaction)?;
        let Some(default) = self.partitions(t).into_iter().find(|c| matches!(c.part.parent,Some((_,Span::Default)))) else { return Ok(()); };
        let node = Node { name:t.name.clone(),key:key.clone(),parts:vec![(1,shape(key,span)?)] };
        for leaf in self.leaves(default) {
            for (_,row) in leaf.scan(&*self.tx()?,self.cancel.as_deref())? {
                self.check_cancel()?;
                if node.find(self,&row)?.is_some() {
                    return Err(SqlError::new("23514",format!(
                        "updated partition constraint for default partition \"{}\" would be violated by some row",default.name))
                        .with_constraint(self.space_name(default.schema),&default.name,""));
                }
            }
        }
        Ok(())
    }

    /// What `pg_get_partition_constraintdef` shows: the conditions that the
    /// bounds of `t` and of the partitions above it set.
    pub(super) fn partition_check(&self, t: &Table) -> Option<String> {
        let mut all = Vec::new();
        let mut child = t;
        for parent in self.above(t) {
            let key = parent.part.key.as_ref()?;
            let (_,span) = child.part.parent.as_ref()?;
            let mut own = Vec::new();
            if matches!(span,Span::Default) {
                let others = self.partitions(parent).into_iter().filter(|c| c.oid != child.oid).filter_map(|c| c.part.parent.as_ref());
                let inner = if key.strategy == Strategy::List {
                    // One list for every value that a sibling holds.
                    let values: Vec<_> = others.filter_map(|(_,s)| match s { Span::List(list) => Some(list.clone()), _ => None }).flatten().collect();
                    if values.is_empty() { child = parent; continue; }
                    self.span_check(parent,key,&Span::List(values))
                } else {
                    let arms: Vec<_> = others.map(|(_,s)| list_text(&self.span_tests(parent,key,s)," AND ")).collect();
                    if arms.is_empty() { child = parent; continue; }
                    let mut all = self.present_text(parent,key);
                    all.push(list_text(&arms," OR "));
                    all
                };
                own.push(format!("(NOT {})",list_text(&inner," AND ")));
            } else { own = self.span_check(parent,key,span); }
            all.push(own);
            child = parent;
        }
        all.reverse();
        let all = all.concat();
        if all.is_empty() { None } else { Some(list_text(&all," AND ")) }
    }

    /// The keys of a range are never NULL, except in a default partition.
    fn present_text(&self, t: &Table, key: &Key) -> Vec<String> {
        key_columns(self,t,key).iter().map(|n| format!("({} IS NOT NULL)",n)).collect()
    }

    fn span_check(&self, t: &Table, key: &Key, span: &Span) -> Vec<String> {
        let mut all = if matches!(span,Span::Range(..)) { self.present_text(t,key) } else { Vec::new() };
        let tests = self.span_tests(t,key,span);
        // A range without ends has the same tests again.
        if tests != all { all.extend(tests); }
        all
    }

    fn span_tests(&self, t: &Table, key: &Key, span: &Span) -> Vec<String> {
        let names = key_columns(self,t,key);
        let mut all: Vec<String> = Vec::new();
        match span {
            Span::Default => {}
            Span::Hash(m,r) => all.push(format!("satisfies_hash_partition('{}'::oid, {}, {}, {})",t.oid,m,r,names.join(", "))),
            Span::List(list) => {
                let (Some(name),Some(p)) = (names.first(),key.parts.first()) else { return all; };
                let values: Vec<_> = list.iter().filter(|v| !v.is_null()).map(|v| typed_text(self,p.ty,v)).collect();
                let test = match values.as_slice() {
                    [] => String::new(),
                    [one] => format!("({} = {})",name,one),
                    _ => format!("({} = ANY (ARRAY[{}]))",name,values.join(", ")),
                };
                if list.iter().any(Value::is_null) {
                    all.push(if test.is_empty() { format!("({} IS NULL)",name) } else { format!("(({} IS NULL) OR {})",name,test) });
                } else {
                    all.push(format!("({} IS NOT NULL)",name));
                    all.push(test);
                }
            }
            Span::Range(from,to) => {
                // The columns that both ends fix are tested once.
                let mut fixed = 0usize;
                for ((name,p),(a,b)) in names.iter().zip(&key.parts).zip(from.iter().zip(to)) {
                    let (End::At(a),End::At(b)) = (a,b) else { break; };
                    if a != b { break; }
                    all.push(format!("({} = {})",name,typed_text(self,p.ty,a)));
                    fixed = fixed.saturating_add(1);
                }
                let rest = |list: &[End]| list.iter().skip(fixed).cloned().collect::<Vec<_>>();
                let (names,parts) = (names.get(fixed..).unwrap_or_default(),key.parts.get(fixed..).unwrap_or_default());
                all.extend(side_text(self,names,parts,&rest(from),true));
                all.extend(side_text(self,names,parts,&rest(to),false));
                if all.is_empty() { all = self.present_text(t,key); }
            }
        }
        all
    }
}
