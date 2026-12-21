//! Versioned catalog entries, keyed by heap OID. Defaults are syntax trees:
//! preserve literal spelling and defer evaluation (including errors) to use.
//! All lengths are checked before reading. Never allocate from a stored count.

use super::{alter, ColumnDef, SqlError, Table, Type, MAX_COLUMNS};
use sql::{BinaryOp, Expr, ExprKind, TypeName, UnaryOp, WhenClause};
use std::collections::{BTreeMap, BTreeSet};
use store::Txn;

use crate::index::{Index, Owner};
use crate::constraints::{Rule, Test};
use sql::Action;
use crate::namespace::{Namespace, Spaces, key};
const VERSION: u8 = 6;
const EXTENDED: u8 = 160;
/// Access method envelope (hash, GIN, GiST indexes); see docs/catalog.md.
const ACCESS: u8 = 220;

fn timing(mode:Option<bool>) -> u8 {
    match mode { None=>0,Some(false)=>1,Some(true)=>2 }
}
const SCHEMA: u8 = 83;

impl crate::named::Named {
    pub fn save(&self, tx: &mut Txn, oid: u32) -> Result<(),SqlError> {
        let mut w = Writer(vec![self.tag(),1]);
        w.0.extend_from_slice(&self.schema.to_le_bytes());
        w.short(self.history.len())?;
        for src in &self.history { w.text(src)?; }
        tx.catalog_put(oid,&w.0)
    }

    fn read(bytes: &[u8]) -> Result<Self,SqlError> {
        let mut r = Reader(bytes);
        let tag = r.byte()?;
        if r.byte()? != 1 { return Err(invalid()); }
        let schema = r.word()?;
        let mut definition: Option<Self> = None;
        for _ in 0..r.short()? {
            let src = r.text()?;
            let mut statements = sql::parse(&src).map_err(|_| invalid())?;
            if let Some(sql::Statement::TypeDdl(n,a,_)) = statements.pop() {
                if !statements.is_empty() { return Err(invalid()); }
                if let Some(t) = &mut definition { t.alter(&a).map_err(|_| invalid())?; }
                else { definition = Some(Self::new(schema,&n.name,&a).map_err(|_| invalid())?); }
                definition.as_mut().ok_or_else(invalid)?.history.push(src);
            } else { return Err(invalid()); }
        }
        definition.filter(|t| t.tag() == tag && r.0.is_empty()).ok_or_else(invalid)
    }
}

impl Namespace {
    pub fn save(&self, tx: &mut Txn, oid: u32) -> Result<(), SqlError> {
        let mut w = Writer(vec![SCHEMA]);
        w.text(&self.name)?;
        w.text(&self.owner)?;
        w.text(&self.comment)?;
        tx.catalog_put(oid,&w.0)
    }
}
const INDEX_VERSION: u8 = 1;

fn invalid() -> SqlError {
    SqlError::new("XX001", "invalid table definition in rattleDB catalog".to_string())
}

fn large() -> SqlError {
    SqlError::new("54000", "table definition too large".to_string())
}

pub(super) fn load(tx: &Txn, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<(BTreeMap<String, Table>, Spaces, super::functions_user::Catalog), SqlError> {
    let mut objects = super::functions_user::Catalog::default();
    let mut spaces = crate::namespace::builtins();
    let mut tables = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut names = BTreeSet::new();
    for (oid, bytes) in tx.catalog_scan()? {
        super::params::check_cancel(cancel)?;
        if let [244, version, data @ ..] = bytes.as_slice() {
            let seq = crate::sequence::Sequence::decode(oid,*version,data)?;
            if !seen.insert(oid) || !names.insert(seq.key()) { return Err(invalid()); }
            objects.sequences.insert(seq.key(), seq);
            continue;
        }
        if matches!(bytes.first(),Some(124|125|126)) {
            if oid < 16384 || !seen.insert(oid) { return Err(invalid()); }
            objects.types.insert(oid,crate::named::Named::read(&bytes)?);
            continue;
        }
        if objects.load(oid, &bytes)? { if !seen.insert(oid) { return Err(invalid()); } continue; }
        if bytes.first() == Some(&SCHEMA) {
            if oid != 2200 && oid < 16384 { return Err(invalid()); }
            let mut reader = Reader(&bytes);
            reader.byte()?;
            let space = Namespace { name: reader.text()?, owner: reader.text()?, comment: reader.text()? };
            if !reader.0.is_empty() || !seen.insert(oid) { return Err(invalid()); }
            if space.name.is_empty() {
                if oid != 2200 { return Err(invalid()); }
                spaces.remove(&oid);
            } else { spaces.insert(oid,space); }
            continue;
        }
        let table = Reader(&bytes).table(oid)?;
        if !names.insert(table.key()) { return Err(invalid()); }
        for index in &table.indexes {
            if !seen.insert(index.oid) || !names.insert(key(table.schema,&index.spec.name)) { return Err(invalid()); }
            tx.open_index(index.oid, index.spec.clone())?;
        }
        if !seen.insert(oid) || tables.insert(table.key(), table).is_some() {
            return Err(invalid());
        }
    }
    let mut unique = BTreeSet::new();
    if spaces.values().any(|s| !unique.insert(s.name.clone())) ||
        objects.sequences.values().any(|s| !spaces.contains_key(&s.schema) || crate::namespace::allow(s.schema).is_err()) ||
        tables.values().any(|t| t.schema == 11 || t.schema == 13317 || t.schema == 99 || !spaces.contains_key(&t.schema)) {
        return Err(invalid());
    }
    // A v1 owned sequence stored a local name in the default. Resolve it
    // while the original public owner is known, independent of session path.
    for seq in objects.sequences.values() {
        if let Some((key,col)) = &seq.owner {
            if let Some(c) = tables.get_mut(key).and_then(|t| t.columns.iter_mut().find(|c| c.name==*col)) {
                if let Some(Expr {kind:ExprKind::Function {name,args,..},..}) = &mut c.default {
                    if name=="nextval" {
                        if let Some(Expr {kind:ExprKind::String(raw),..}) = args.first_mut() {
                            if *raw==seq.name { *raw = seq.id.to_string(); }
                        }
                    }
                }
            }
        }
    }
    objects.link(&tables,&spaces)?;
    let security = &mut objects.security;
    security.database = tx.space();
    security.owner = security.databases.get(&security.database).map_or(10,|d| d.owner);
    Ok((tables,spaces,objects))
}

impl Table {
    pub fn save(&self, tx: &mut Txn) -> Result<(), SqlError> {
        // The view envelope precedes a complete versioned table record.
        let mut w = Writer(Vec::new());
        if let Some(view) = &self.view {
            w.0.push(if view.materialized { 121 } else if view.invoker { 122 } else { 120 });
            w.flag(view.populated);
            w.text(&view.check)?;
            w.text(&view.source)?;
            w.short(view.dependencies.len())?;
            for &id in &view.dependencies { w.oid(id); }
            // Zero cannot be a table version or column extension.
            if !view.calls.is_empty() {
                w.0.push(0);
                w.short(view.calls.len())?;
                for &id in &view.calls { w.oid(id); }
            }
        }
        // OID extensions live outside the base format, including on views.
        if self.columns.iter().any(|c| c.domain != 0 || matches!(c.ty.element().unwrap_or(c.ty),Type::Named(_))) {
            w.0.push(123);
            w.short(self.columns.len())?;
            for c in &self.columns {
                w.0.extend_from_slice(&c.domain.to_le_bytes());
                let id = match c.ty.element().unwrap_or(c.ty) { Type::Named(id) => id, _ => 0 };
                w.0.extend_from_slice(&id.to_le_bytes());
            }
        }
        let general: Vec<_> = self.indexes.iter().enumerate().filter_map(|(n,x)| x.extra.access.as_ref().map(|a| (n,a))).collect();
        if !general.is_empty() {
            w.0.push(ACCESS);
            w.0.push(1);
            w.short(general.len())?;
            for (n,a) in general {
                w.short(n)?;
                w.0.push(a.method.code());
                w.short(a.classes.len())?;
                for &c in &a.classes { w.oid(c); }
                w.short(a.operators.len())?;
                for o in &a.operators { w.text(o)?; }
                w.short(a.options.len())?;
                for (k,v) in &a.options { w.text(k)?; w.text(v)?; }
            }
        }
        let extended = !self.generated.is_empty() || self.indexes.iter().any(|x| {
            let e = &x.extra;
            !e.include.is_empty() || !e.expressions.is_empty() || e.predicate.is_some() ||
                e.options != sql::KeyOptions::default() || e.fillfactor.is_some()
        }) || self.rules.iter().any(|r|matches!(&r.test,Test::Foreign(f) if f.mode.is_some()));
        w.0.push(if extended { EXTENDED } else { VERSION });
        w.text(&self.name)?;
        w.text(self.key_name.as_deref().unwrap_or(""))?;
        w.short(self.columns.len())?;
        for c in &self.columns {
            w.text(&c.name)?;
            let oid = if matches!(c.ty.element().unwrap_or(c.ty),Type::Named(_)) {
                if c.ty.element().is_some() { 1009 } else { 25 }
            } else { c.ty.oid() };
            w.short(oid as usize)?;
            w.short(usize::from(c.dimensions))?;
            w.0.extend_from_slice(&c.typmod().to_le_bytes());
            w.flag(c.not_null);
            w.flag(c.small);
            w.0.push(match c.identity { None => 0, Some(false) => 1, Some(true) => 2 });
            w.optional(c.default.as_ref(), sql::MAX_HEIGHT)?;
            if extended { w.optional(c.generated.as_ref(),sql::MAX_HEIGHT)?; }
        }
        w.short(self.primary_key.len())?;
        for &i in &self.primary_key { w.short(i)?; }
        w.short(self.indexes.len())?;
        for index in &self.indexes {
            w.0.push(INDEX_VERSION);
            w.text(&index.spec.name)?;
            w.0.extend_from_slice(&self.oid.to_le_bytes());
            w.0.extend_from_slice(&index.oid.to_le_bytes());
            w.flag(index.spec.unique);
            w.0.push(match index.owner { Owner::None => 0, Owner::Primary => 1, Owner::Unique => 2 });
            if extended {
                let e = &index.extra;
                w.0.push(timing(e.options.mode));
                w.flag(e.options.nulls_equal);
                w.flag(e.options.exclude);
                w.0.push(e.fillfactor.unwrap_or(0) as u8);
                w.short(e.include.len())?;
                for &i in &e.include { w.short(i)?; }
                w.optional(e.predicate.as_ref().map(|(expr,_)|expr),sql::MAX_HEIGHT)?;
                for (n,(expr,_)) in &e.expressions {
                    w.0.push(u8::try_from(*n).map_err(|_|large())?);
                    w.expr(expr,sql::MAX_HEIGHT)?;
                }
                w.0.push(255);
            }
            w.short(index.keys.len())?;
            // An access method tree's columns are physical; its keys have no order options.
            for (n,&i) in index.keys.iter().enumerate() {
                let col = if index.extra.access.is_some() { None } else { index.spec.columns.get(n) };
                w.short(i)?;
                w.flag(col.map_or(false,|c| c.desc));
                w.flag(col.map_or(false,|c| c.nulls_first));
            }
        }
        w.short(self.rules.len())?;
        for rule in &self.rules {
            w.0.extend_from_slice(&rule.oid.to_le_bytes());
            w.text(&rule.name)?;
            w.flag(rule.valid);
            match &rule.test {
                Test::Check(expr) => { w.0.push(0); w.expr(expr,sql::MAX_HEIGHT)?; }
                Test::Foreign(f) => {
                    w.0.push(1);
                    if extended { w.0.push(timing(f.mode)); }
                    w.text(&f.parent)?;
                    w.flag(f.full);
                    w.short(f.columns.len())?;
                    for (c,k) in f.columns.iter().zip(&f.keys) { w.text(c)?; w.text(k)?; }
                    w.action(&f.delete)?;
                    w.action(&f.update)?;
                }
            }
        }
        w.0.extend_from_slice(&self.schema.to_le_bytes());
        w.text(&self.owner)?;
        w.short(self.comments.len())?;
        for ((oid,n),comment) in &self.comments {
            w.0.extend_from_slice(&oid.to_le_bytes());
            w.short(*n)?;
            w.text(comment)?;
        }
        tx.catalog_put(self.oid, &w.0)
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn action(&mut self, action: &Action) -> Result<(), SqlError> {
        self.0.push(match action {
            Action::NoAction => 0, Action::Restrict => 1, Action::Cascade => 2,
            Action::SetNull(_) => 3, Action::SetDefault(_) => 4,
        });
        if let Action::SetNull(cols) | Action::SetDefault(cols) = action {
            self.short(cols.len())?;
            for id in cols { self.text(&id.name)?; }
        }
        Ok(())
    }

    fn flag(&mut self, value: bool) {
        self.0.push(u8::from(value));
    }

    fn short(&mut self, n: usize) -> Result<(), SqlError> {
        self.0.extend_from_slice(&u16::try_from(n).map_err(|_| large())?.to_le_bytes());
        Ok(())
    }

    fn text(&mut self, s: &str) -> Result<(), SqlError> {
        self.short(s.len())?;
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }

    fn optional(&mut self, e: Option<&Expr>, depth: usize) -> Result<(), SqlError> {
        self.flag(e.is_some());
        if let Some(e) = e { self.expr(e, depth)?; }
        Ok(())
    }

    fn expr(&mut self, e: &Expr, depth: usize) -> Result<(), SqlError> {
        use ExprKind::*;
        let d = depth.checked_sub(1).ok_or_else(large)?;
        if self.0.len() > 8155 { return Err(large()); }
        match &e.kind {
            Null => self.0.push(0),
            Bool(b) => { self.0.push(1); self.flag(*b); }
            Number(s) => { self.0.push(2); self.text(s)?; }
            String(s) => { self.0.push(3); self.text(s)?; }
            Unary { op, operand } => {
                self.0.push(4);
                self.0.push(match op {
                    UnaryOp::Not => 0, UnaryOp::Minus => 1, UnaryOp::Plus => 2,
                    UnaryOp::Other(_) => return Err(invalid()),
                });
                self.expr(operand, d)?;
            }
            Binary { op, left, right } => {
                self.0.push(5);
                self.text(op.symbol())?;
                self.expr(left, d)?;
                self.expr(right, d)?;
            }
            IsNull { operand, negated } => {
                self.0.push(6);
                self.flag(*negated);
                self.expr(operand, d)?;
            }
            IsBool { operand, value, negated } => {
                self.0.push(7);
                self.flag(*negated);
                self.0.push(match value { None => 0, Some(false) => 1, Some(true) => 2 });
                self.expr(operand, d)?;
            }
            IsDistinctFrom { left, right, negated } => {
                self.0.push(8);
                self.flag(*negated);
                self.expr(left, d)?;
                self.expr(right, d)?;
            }
            Between { operand, low, high, negated, symmetric } => {
                self.0.push(9);
                self.flag(*negated);
                self.flag(*symmetric);
                self.expr(operand, d)?;
                self.expr(low, d)?;
                self.expr(high, d)?;
            }
            InList { operand, list, negated } => {
                self.0.push(10);
                self.flag(*negated);
                self.expr(operand, d)?;
                self.short(list.len())?;
                for item in list { self.expr(item, d)?; }
            }
            Like { operand, pattern, escape, negated, case_insensitive } => {
                self.0.push(11);
                self.flag(*negated);
                self.flag(*case_insensitive);
                self.expr(operand, d)?;
                self.expr(pattern, d)?;
                self.optional(escape.as_deref(), d)?;
            }
            Cast { operand, type_name } => {
                self.0.push(12);
                self.text(&type_name.name)?;
                self.short(type_name.modifiers.len())?;
                for n in &type_name.modifiers { self.0.extend_from_slice(&n.to_le_bytes()); }
                self.expr(operand, d)?;
            }
            Function { name, args, star, distinct } => {
                self.0.push(13);
                self.text(name)?;
                self.flag(*star);
                self.flag(*distinct);
                self.short(args.len())?;
                for arg in args { self.expr(arg, d)?; }
            }
            Case { operand, whens, else_result } => {
                self.0.push(14);
                self.optional(operand.as_deref(), d)?;
                self.short(whens.len())?;
                for w in whens {
                    self.expr(&w.condition, d)?;
                    self.expr(&w.result, d)?;
                }
                self.optional(else_result.as_deref(), d)?;
            }
            Column { table, name } => {
                self.0.push(15);
                self.text(table.as_deref().unwrap_or(""))?;
                self.text(name)?;
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
}

pub(super) fn legacy_keys(oid:u32, bytes:&[u8]) -> Result<bool,SqlError> {
    match bytes.first() {
        Some(2|3) => Ok(true),
        Some(4) => Reader(bytes).decode(oid).map(|p| p.1),
        _ => Ok(false),
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SqlError> {
        let bytes = self.0.get(..n).ok_or_else(invalid)?;
        self.0 = self.0.get(n..).ok_or_else(invalid)?;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, SqlError> {
        self.take(1)?.first().copied().ok_or_else(invalid)
    }

    fn flag(&mut self) -> Result<bool, SqlError> {
        match self.byte()? { 0 => Ok(false), 1 => Ok(true), _ => Err(invalid()) }
    }

    fn short(&mut self) -> Result<usize, SqlError> {
        let mut buf = [0; 2];
        buf.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(buf) as usize)
    }

    fn text(&mut self) -> Result<String, SqlError> {
        let n = self.short()?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| invalid())
    }

    fn action(&mut self) -> Result<Action, SqlError> {
        Ok(match self.byte()? {
            0 => Action::NoAction, 1 => Action::Restrict, 2 => Action::Cascade,
            tag @ (3 | 4) => {
                let mut ids = Vec::new();
                for _ in 0..self.short()? { ids.push(sql::Ident { name:self.text()?, position:0 }); }
                if tag == 3 { Action::SetNull(ids) } else { Action::SetDefault(ids) }
            }
            _ => return Err(invalid()),
        })
    }

    fn timing(&mut self) -> Result<Option<bool>,SqlError> {
        match self.byte()? { 0=>Ok(None),1=>Ok(Some(false)),2=>Ok(Some(true)),_=>Err(invalid()) }
    }

    fn table(&mut self, oid: u32) -> Result<Table, SqlError> {
        self.decode(oid).map(|p| p.0)
    }

    fn decode(&mut self, oid: u32) -> Result<(Table,bool), SqlError> {
        // The DML fork added two bytes per column and a mandatory rule list.
        // Accept a legacy layout only if it consumes the complete record.
        if self.0.first() == Some(&4) {
            if let Ok(table) = Reader(self.0).layout(true,oid) { return Ok(table); }
        }
        self.layout(self.0.first() == Some(&VERSION),oid)
    }

    fn layout(&mut self, dml: bool, oid: u32) -> Result<(Table,bool), SqlError> {
        let mut version = self.byte()?;
        let view = if matches!(version,120|121|122) {
            let materialized = version == 121;
            let invoker = version == 122;
            let populated = self.flag()?;
            let check = self.text()?;
            if !matches!(check.as_str(),""|"LOCAL"|"CASCADED") || (!materialized && !populated) { return Err(invalid()); }
            let source = self.text()?;
            let mut dependencies = Vec::new();
            for _ in 0..self.short()? { dependencies.push(self.word()?); }
            version = self.byte()?;
            let mut calls=Vec::new();
            if version==0 {
                for _ in 0..self.short()? { calls.push(self.word()?); }
                version=self.byte()?;
            }
            Some(crate::views::Definition { materialized,invoker,populated,check,source,dependencies,calls })
        } else { None };
        let mut types = Vec::new();
        if version == 123 {
            for _ in 0..self.short()? { types.push((self.word()?,self.word()?)); }
            version = self.byte()?;
        }
        let mut methods = BTreeMap::new();
        if version == ACCESS {
            if self.byte()? != 1 { return Err(invalid()); }
            for _ in 0..self.short()? {
                let n = self.short()?;
                let method = am::Method::from_code(self.byte()?).ok_or_else(invalid)?;
                let mut classes = Vec::new();
                for _ in 0..self.short()? { classes.push(self.word()?); }
                let mut operators = Vec::new();
                for _ in 0..self.short()? { operators.push(self.text()?); }
                let mut options = Vec::new();
                for _ in 0..self.short()? { options.push((self.text()?,self.text()?)); }
                let access = crate::methods::Access { method,classes,operators,options };
                if methods.insert(n,access).is_some() { return Err(invalid()); }
            }
            if methods.is_empty() { return Err(invalid()); }
            version = self.byte()?;
        }
        if !matches!(version, 1 | 2 | 3 | 4 | 5 | VERSION | EXTENDED) { return Err(invalid()); }
        let extended = version == EXTENDED;
        let dml = dml || version >= VERSION;
        let name = self.text()?;
        let key = self.text()?;
        let key_name = if key.is_empty() { None } else { Some(key) };
        let count = self.short()?;
        if name.is_empty() || count > MAX_COLUMNS { return Err(invalid()); }
        if !types.is_empty() && types.len() != count { return Err(invalid()); }
        let mut columns = Vec::new();
        let mut names = BTreeSet::new();
        for _ in 0..count {
            let name = self.text()?;
            if name.is_empty() || !names.insert(name.clone()) { return Err(invalid()); }
            let ty = match self.short()? {
                16 => Type::Bool, 20 => Type::Int8, 23 => Type::Int4, 25 => Type::Text,
                701 => Type::Float8, 1042 => Type::Bpchar, 1043 => Type::Varchar,
                oid if version >= 2 => Type::extended(oid as u32).ok_or_else(invalid)?,
                _ => return Err(invalid()),
            };
            let dimensions = if version >= 5 { u16::try_from(self.short()?).map_err(|_| invalid())? }
                else { u16::from(ty.element().is_some()) };
            let mut buf = [0; 4];
            buf.copy_from_slice(self.take(4)?);
            let max_length = match i32::from_le_bytes(buf) {
                -1 => None,
                n if n >= 4 && ty.element().unwrap_or(ty) == Type::Numeric => {
                    let raw = (n - 4) as usize;
                    let (p, s) = crate::bind::precision(raw);
                    if !(1..=1000).contains(&p) || s.abs() > 1000 || raw & 0xf800 != 0 { return Err(invalid()); }
                    Some(raw)
                }
                n if n >= 5 && n <= 10485764 && matches!(ty.element().unwrap_or(ty), Type::Bpchar | Type::Varchar) =>
                    Some((n - 4) as usize),
                _ => return Err(invalid()),
            };
            let not_null = self.flag()?;
            let small = dml && self.flag()?;
            let identity = if !dml { None } else {
                match self.byte()? { 0 => None, 1 => Some(false), 2 => Some(true), _ => return Err(invalid()) }
            };
            let default = if self.flag()? { Some(self.expr(sql::MAX_HEIGHT)?) } else { None };
            let (domain,id) = types.get(columns.len()).copied().unwrap_or((0,0));
            let ty = match (id,ty) {
                (0,t) => t,
                (n,Type::Text) if n >= 16384 => Type::Named(n),
                (n,Type::Array(25)) if n >= 16384 => Type::Array(n),
                _ => return Err(invalid()),
            };
            let generated = if extended && self.flag()? { Some(self.expr(sql::MAX_HEIGHT)?) } else { None };
            if generated.is_some() && (identity.is_some() || default.is_some()) { return Err(invalid()); }
            let c = ColumnDef { generated, domain, identity, small, dimensions, name, ty, max_length, not_null, default };
            alter::validate_default(&c).map_err(|_| invalid())?;
            columns.push(c);
        }
        let mut primary_key = Vec::new();
        for _ in 0..self.short()? {
            let i = self.short()?;
            if primary_key.contains(&i) || !columns.get(i).ok_or_else(invalid)?.not_null {
                return Err(invalid());
            }
            primary_key.push(i);
        }
        let mut base = Table { view,generated:Vec::new(),rules:Vec::new(),schema:2200,owner:String::new(),
            comments:BTreeMap::new(),oid,name,columns,key_name,primary_key,indexes:Vec::new() };
        base.bind_generated().map_err(|_|invalid())?;
        let mut indexes = Vec::new();
        let mut primary = false;
        // Types-v2 ends after the primary ordinals. Index-v2 always
        // writes a count, even for an empty list. V3 requires that count.
        if version >= 3 || (version == 2 && !self.0.is_empty()) {
            for position in 0..self.short()? {
                let access = methods.remove(&position);
                if self.byte()? != INDEX_VERSION { return Err(invalid()); }
                let index_name = self.text()?;
                if index_name.is_empty() || self.word()? != oid { return Err(invalid()); }
                let rel = self.word()?;
                let unique = self.flag()?;
                let owner = match self.byte()? {
                    0 => Owner::None,
                    1 if (extended || unique) && !primary => Owner::Primary,
                    2 if extended || unique => Owner::Unique,
                    _ => return Err(invalid()),
                };
                let mut extra = crate::index::Extra::default();
                if extended {
                    extra.options.mode = self.timing()?;
                    extra.options.nulls_equal = self.flag()?;
                    extra.options.exclude = self.flag()?;
                    let general = access.is_some() && extra.options.exclude && !unique;
                    if owner!=Owner::None && unique==extra.options.mode.is_some() && !general ||
                        owner==Owner::None && extra.options.mode.is_some() ||
                        extra.options.exclude && owner!=Owner::Unique { return Err(invalid()); }
                    extra.fillfactor = match self.byte()? { 0=>None,n @ 10..=100=>Some(i64::from(n)),_=>return Err(invalid()) };
                    for _ in 0..self.short()? {
                        let i = self.short()?;
                        if i>=count { return Err(invalid()); }
                        extra.include.push(i);
                    }
                    if self.flag()? {
                        let e = self.expr(sql::MAX_HEIGHT)?;
                        let b = base.stored(&e,"index predicate",None).map_err(|_|invalid())?;
                        extra.predicate = Some((e,b));
                    }
                    loop {
                        let n = usize::from(self.byte()?);
                        if n==255 { break; }
                        if n>=32 { return Err(invalid()); }
                        let e = self.expr(sql::MAX_HEIGHT)?;
                        let b = base.stored(&e,"index expression",None).map_err(|_|invalid())?;
                        if extra.expressions.insert(n,(e,b)).is_some() { return Err(invalid()); }
                    }
                }
                let mut keys = Vec::new();
                let mut order = Vec::new();
                let width = self.short()?;
                if width == 0 || width > 32 { return Err(invalid()); }
                if width.saturating_add(extra.include.len())>32 || extra.expressions.keys().any(|&n|n>=width) { return Err(invalid()); }
                for n in 0..width {
                    let i = self.short()?;
                    let ty = match extra.expressions.get(&n) {
                        Some((_,b)) if i==crate::index::EXPR => b.ty,
                        None => base.columns.get(i).ok_or_else(invalid)?.ty,
                        _ => return Err(invalid()),
                    };
                    keys.push(i);
                    order.push(btree::Column { ty,
                        desc: self.flag()?, nulls_first: self.flag()? });
                }
                let order = match access {
                    None => order,
                    Some(access) => {
                        let types: Vec<_> = order.iter().map(|c| c.ty).collect();
                        if unique || owner == Owner::Primary || order.iter().any(|c| c.desc || c.nulls_first) ||
                            extra.options.exclude != !access.operators.is_empty() ||
                            !crate::methods::stored(&access,&types) { return Err(invalid()); }
                        let physical = access.spec(&types);
                        extra.access = Some(std::sync::Arc::new(access));
                        physical
                    }
                };
                if owner == Owner::Primary {
                    primary = true;
                    if keys != base.primary_key || base.key_name.as_ref() != Some(&index_name) { return Err(invalid()); }
                }
                let spec = btree::Spec { name: index_name, unique, columns: order };
                indexes.push(Index { extra,oid: rel, keys, spec, owner });
            }
            if primary == base.primary_key.is_empty() || !methods.is_empty() { return Err(invalid()); }
        }
        if !methods.is_empty() { return Err(invalid()); }
        let mut rules = Vec::new();
        if dml {
            for n in 0..self.short()? {
                let rule_oid = if version >= 6 { self.word()? }
                    else { oid.wrapping_mul(65537).wrapping_add(n as u32) };
                let name = self.text()?;
                let valid = self.flag()?;
                let test = match self.byte()? {
                    0 => Test::Check(self.expr(sql::MAX_HEIGHT)?),
                    1 => {
                        let mode = if extended { self.timing()? } else { None };
                        let parent = self.text()?;
                        let full = self.flag()?;
                        let mut columns = Vec::new();
                        let mut keys = Vec::new();
                        let width = self.short()?;
                        if width == 0 || width > 32 { return Err(invalid()); }
                        for _ in 0..width {
                            columns.push(self.text()?);
                            keys.push(self.text()?);
                        }
                        Test::Foreign(crate::constraints::Foreign { mode,parent, columns, keys, full,
                            delete:self.action()?, update:self.action()? })
                    }
                    _ => return Err(invalid()),
                };
                rules.push(Rule { oid:rule_oid,name, valid, test });
            }
        }
        let mut schema = 2200;
        // Pre-v5 definitions carry no owner: the historical bootstrap name,
        // which grants::legacy_identity maps to OID 10.
        let mut owner = "krait".to_string();
        let mut comments = BTreeMap::new();
        // The other v4 writers ended the same index list. Only w7-catalog
        // appended a namespace trailer. In v5 this trailer is mandatory.
        let old_keys = version < 4 || (version == 4 && (dml || !self.0.is_empty()));
        if version >= 5 || (!dml && version == 4 && !self.0.is_empty()) {
            schema = self.word()?;
            owner = self.text()?;
            for _ in 0..self.short()? {
                let relation = self.word()?;
                let ordinal = self.short()?;
                if comments.insert((relation,ordinal),self.text()?).is_some() { return Err(invalid()); }
            }
        }
        if !self.0.is_empty() || (base.primary_key.is_empty() && base.key_name.is_some()) { return Err(invalid()); }
        Ok((Table { rules, schema, owner, comments, indexes, ..base },old_keys))
    }

    fn word(&mut self) -> Result<u32, SqlError> {
        let mut buf = [0; 4];
        buf.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(buf))
    }

    fn boxed(&mut self, depth: usize) -> Result<Box<Expr>, SqlError> {
        Ok(Box::new(self.expr(depth)?))
    }

    fn optional(&mut self, depth: usize) -> Result<Option<Box<Expr>>, SqlError> {
        if self.flag()? { Ok(Some(self.boxed(depth)?)) } else { Ok(None) }
    }

    fn list(&mut self, depth: usize) -> Result<Vec<Expr>, SqlError> {
        let mut list = Vec::new();
        for _ in 0..self.short()? { list.push(self.expr(depth)?); }
        Ok(list)
    }

    fn binary(&mut self) -> Result<BinaryOp, SqlError> {
        use BinaryOp::*;
        match self.text()?.as_str() {
            "AND" => Ok(And), "OR" => Ok(Or), "=" => Ok(Eq), "<>" => Ok(NotEq),
            "<" => Ok(Lt), "<=" => Ok(LtEq), ">" => Ok(Gt), ">=" => Ok(GtEq),
            "+" => Ok(Add), "-" => Ok(Sub), "*" => Ok(Mul), "/" => Ok(Div),
            "%" => Ok(Mod), "^" => Ok(Pow), "||" => Ok(Concat),
            s @ ("->" | "->>" | "#>" | "#>>" | "@>" | "<@" | "?" | "?|" | "?&" |
                "&&" | "<<" | ">>" | "&<" | "&>" | "-|-" | "<<=" | ">>=" | "#-" | "@?" | "@@" | "~" | "~*" | "!~" | "!~*") => Ok(Other(s.to_string())),
            _ => Err(invalid()),
        }
    }

    fn expr(&mut self, depth: usize) -> Result<Expr, SqlError> {
        use ExprKind::*;
        let d = depth.checked_sub(1).ok_or_else(invalid)?;
        let kind = match self.byte()? {
            0 => Null,
            1 => Bool(self.flag()?),
            2 => Number(self.text()?),
            3 => String(self.text()?),
            4 => {
                let op = match self.byte()? {
                    0 => UnaryOp::Not, 1 => UnaryOp::Minus, 2 => UnaryOp::Plus,
                    _ => return Err(invalid()),
                };
                Unary { op, operand: self.boxed(d)? }
            }
            5 => Binary { op: self.binary()?, left: self.boxed(d)?, right: self.boxed(d)? },
            6 => IsNull { negated: self.flag()?, operand: self.boxed(d)? },
            7 => {
                let negated = self.flag()?;
                let value = match self.byte()? {
                    0 => None, 1 => Some(false), 2 => Some(true), _ => return Err(invalid()),
                };
                IsBool { operand: self.boxed(d)?, negated, value }
            }
            8 => IsDistinctFrom { negated: self.flag()?, left: self.boxed(d)?, right: self.boxed(d)? },
            9 => Between { negated: self.flag()?, symmetric: self.flag()?, operand: self.boxed(d)?,
                low: self.boxed(d)?, high: self.boxed(d)? },
            10 => InList { negated: self.flag()?, operand: self.boxed(d)?, list: self.list(d)? },
            11 => Like { negated: self.flag()?, case_insensitive: self.flag()?, operand: self.boxed(d)?,
                pattern: self.boxed(d)?, escape: self.optional(d)? },
            12 => {
                let name = self.text()?;
                let mut modifiers = Vec::new();
                for _ in 0..self.short()? {
                    let mut buf = [0; 8];
                    buf.copy_from_slice(self.take(8)?);
                    modifiers.push(i64::from_le_bytes(buf));
                }
                let type_name = TypeName { dimensions: u16::from(name.ends_with("[]")), name, modifiers, position: 0 };
                Cast { type_name, operand: self.boxed(d)? }
            }
            15 => {
                let table = self.text()?;
                Column { table: if table.is_empty() { None } else { Some(table) }, name:self.text()? }
            }
            13 => Function { name: self.text()?, star: self.flag()?, distinct: self.flag()?, args: self.list(d)? },
            14 => {
                let operand = self.optional(d)?;
                let mut whens = Vec::new();
                for _ in 0..self.short()? {
                    whens.push(WhenClause { condition: self.expr(d)?, result: self.expr(d)? });
                }
                Case { operand, whens, else_result: self.optional(d)? }
            }
            _ => return Err(invalid()),
        };
        let height = kind.child_height().checked_add(1).ok_or_else(invalid)?;
        Ok(Expr { kind, height, position: 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pre-databases directory's objects move to database `rattledb`.
    fn open_upgraded(dir: &str) -> crate::Engine {
        let db = crate::Engine::open(dir, store::Options::default()).unwrap();
        crate::Engine::from_store(db.store().unwrap().in_space(crate::databases::UPGRADED), None).unwrap()
    }

    #[test]
    fn version_one_catalog() {
        // t(x int4), no default or primary key.
        let b = [1,1,0,b't',0,0,1,0,1,0,b'x',23,0,255,255,255,255,0,0,0,0];
        assert!(Reader(&b).table(100).is_ok());
    }

    /// Encode the common legacy prefix independently of the current
    /// writer, including a real heap row and, for index-v2, its tree.
    fn legacy(dir: &str, version: u8, indexed: bool, numeric: bool, routines: bool) -> Result<u32, SqlError> {
        let store = store::Store::open(dir, store::Options::default())?;
        let mut tx = store.begin()?;
        let oid = tx.create_relation()?;
        let (ty,raw) = if version == 4 && numeric { (Type::Numeric.array(),"{1.00}") }
            else if numeric { (Type::Numeric,"1.00") }
            else if version >= 3 && !routines { (Type::Array(25),"{one,NULL}") }
            else { (Type::Int4,"1") };
        let row = vec![types::parse_text(ty,raw)?];
        let tid = tx.insert(oid, &row)?;
        let mut w = Writer(vec![version]);
        w.text("t")?;
        w.text("pk")?;
        w.short(1)?;
        w.text("x")?;
        w.short(ty.oid() as usize)?;
        if version==5 { w.short(0)?; }
        let typmod: i32 = if numeric { (8 << 16) + 2 + 4 } else { -1 };
        w.0.extend_from_slice(&typmod.to_le_bytes());
        w.0.extend_from_slice(&[1, 0, 1, 0, 0, 0]); // NOT NULL, no default, PK (x)
        let mut tree = 0;
        if indexed {
            let spec = btree::Spec { name: "pk".to_string(), unique: true,
                columns: vec![btree::Column::new(ty, false)] };
            tree = tx.build_index(spec, &[(row, tid)])?;
            w.0.extend_from_slice(&[1, 0, 1]);
            w.text("pk")?;
            w.0.extend_from_slice(&oid.to_le_bytes());
            w.0.extend_from_slice(&tree.to_le_bytes());
            w.0.extend_from_slice(&[1, 1, 1, 0, 0, 0, 0, 0]);
        }
        if version==5 {
            w.0.extend_from_slice(&2200u32.to_le_bytes());
            w.text("krait")?; // as the pre-rename build wrote it
            w.short(0)?;
        }
        if version==4 && !numeric && !routines {
            // The namespace tag shares the heap with the competing v4 layout.
            let schema = tx.create_relation()?;
            let mut space = Writer(vec![83]);
            for value in ["archive","krait","prior"] { space.text(value)?; }
            tx.catalog_put(schema,&space.0)?;
            w.0.extend_from_slice(&schema.to_le_bytes());
            w.text("owner")?;
            w.short(1)?;
            w.0.extend_from_slice(&oid.to_le_bytes());
            w.short(0)?;
            w.text("legacy")?;
        }
        tx.catalog_put(oid, &w.0)?;
        if routines {
            for (kind, sql) in [
                (241, "create function bump() returns trigger language plpgsql as $$begin new.x:=new.x+1; return new; end$$"),
                (242, "create trigger inc before insert on t for each row execute function bump()"),
                (243, "create trigger off_inc before insert on t for each row execute function bump()"),
            ] {
                let mut bytes = vec![kind, 1];
                bytes.extend_from_slice(sql.as_bytes());
                let id = tx.catalog_oid()?;
                tx.catalog_put(id, &bytes)?;
            }
        }
        tx.commit()?;
        store.close()?;
        Ok(tree)
    }

    /// Reproduce the DML fork's column flags, CHECK tree and tag 244 v1
    /// independently of the current writer. Consume the counter across reopen.
    #[test]
    fn upgrade_dml_v4() {
        use types::Value::*;
        let dir = format!("{}/upgrade-dml",std::env::var("TEST_TMPDIR").unwrap());
        let store = store::Store::open(&dir, store::Options::default()).unwrap();
        let mut tx = store.begin().unwrap();
        let oid = tx.create_relation().unwrap();
        let id = tx.catalog_oid().unwrap();
        let heap = tx.create_relation().unwrap();
        tx.insert(heap,&[Int8(8),Bool(true)]).unwrap();
        let mut bytes = vec![244,1];
        bytes.extend(store::encode_row(&[Text("t_i_seq".to_string()),Int8(i64::from(heap)),Int4(2),
            Int8(1),Int8(1),Int8(32767),Int8(1),Bool(false),Int8(1),
            Text("t".to_string()),Text("i".to_string())]).unwrap());
        tx.catalog_put(id,&bytes).unwrap();
        let mut w = Writer(vec![4]);
        for s in ["t",""] { w.text(s).unwrap(); }
        w.short(1).unwrap();
        w.text("i").unwrap();
        w.short(23).unwrap();
        w.0.extend_from_slice(&[255,255,255,255,1,1,1,1,13]);
        w.text("nextval").unwrap();
        w.0.extend_from_slice(&[0,0,1,0,3]);
        w.text("t_i_seq").unwrap();
        w.0.extend_from_slice(&[0,0,0,0,1,0]);
        w.text("positive").unwrap();
        w.0.extend_from_slice(&[1,0,5]);
        w.text(">").unwrap();
        w.0.push(15);
        w.text("").unwrap();
        w.text("i").unwrap();
        w.0.push(2);
        w.text("0").unwrap();
        tx.catalog_put(oid,&w.0).unwrap();
        tx.insert(oid,&[Int4(8)]).unwrap();
        tx.commit().unwrap();
        store.close().unwrap();
        for n in [9,10] {
            let mut db = open_upgraded(&dir);
            assert!(db.tables.get("t").unwrap().columns.first().unwrap().identity==Some(false));
            assert!(db.tables.get("t").unwrap().columns.first().unwrap().ty==Type::Int2);
            let select = sql::parse("select i from t where i=8").unwrap();
            assert!(db.execute(select.first().unwrap()).unwrap().rows==vec![vec![Some("8".to_string())]]);
            let insert = sql::parse("insert into t default values returning i").unwrap();
            assert!(db.execute(insert.first().unwrap()).unwrap().rows==vec![vec![Some(n.to_string())]]);
            let bad = sql::parse("insert into t values(-1)").unwrap();
            assert!(db.execute(bad.first().unwrap()).unwrap_err().code=="23514");
            if n==9 {
                for stmt in sql::parse("create index ix on t(i); alter sequence t_i_seq cache 1").unwrap() {
                    db.execute(&stmt).unwrap();
                }
            }
            db.close().unwrap();
        }
    }

    #[test]
    fn upgrade_catalogs() {
        let root = std::env::var("TEST_TMPDIR").unwrap();
        for (name, version, indexed, numeric) in [
            ("m2", 1, false, false), ("index", 2, true, false), ("types", 2, false, true),
            ("plpgsql", 2, true, false), ("pl-v3", 3, true, false), ("types-v4", 4, true, true),
            ("trunk", 3, true, true), ("text-array", 3, true, false),
            ("w8",4,true,false), ("catalog",4,true,false), ("v5",5,true,true),
        ] {
            let dir = format!("{}/upgrade-{}", root, name);
            let routines = matches!(name, "plpgsql" | "pl-v3" | "w8");
            let tree = legacy(&dir, version, indexed, numeric, routines).unwrap();
            let mut db = open_upgraded(&dir);
            if name=="catalog" {
                db.execute(sql::parse("set search_path=archive").unwrap().first().unwrap()).unwrap();
            }
            let table = db.tables.values().next().unwrap();
            if name=="catalog" {
                assert!(table.owner=="owner" && table.comments.get(&(table.oid,0)).map(String::as_str)==Some("legacy"));
                assert!(db.space_name(table.schema)=="archive");
                let owner=db.owner_id(table.oid);
                assert!(owner>=16384 && db.sec().name(owner)=="owner" && !db.sec().admin(owner));
            }
            let pk = table.indexes.first().unwrap().oid;
            let array = name == "text-array" || name=="catalog";
            assert!(!indexed || (pk != tree) == array);
            let sql = "create index second on t(x desc)";
            db.execute(sql::parse(sql).unwrap().first().unwrap()).unwrap();
            if version == 3 && !array && !routines {
                for stmt in sql::parse("alter table t add constraint positive check (x>0); create sequence upgraded; select nextval('upgraded')").unwrap() {
                    db.execute(&stmt).unwrap();
                }
            }
            db.close().unwrap();
            let mut db = open_upgraded(&dir);
            if name=="catalog" {
                db.execute(sql::parse("set search_path=archive").unwrap().first().unwrap()).unwrap();
            }
            let table = db.tables.values().next().unwrap();
            if name=="catalog" {
                assert!(table.owner=="owner" && table.comments.get(&(table.oid,0)).map(String::as_str)==Some("legacy"));
                assert!(db.space_name(table.schema)=="archive");
                let owner=db.owner_id(table.oid);
                assert!(owner>=16384 && db.sec().name(owner)=="owner" && !db.sec().admin(owner));
            }
            assert!(table.indexes.len() == 2 && table.indexes.first().unwrap().oid == pk);
            let select = sql::parse(if array { "select x from t where x = '{one,NULL}'" }
                else if version == 4 && numeric { "select x from t where x = '{1}'" }
                else { "select x from t where x = 1" }).unwrap();
            let result = db.execute(select.first().unwrap()).unwrap();
            assert!(result.rows == vec![vec![Some(if array { "{one,NULL}" } else if version == 4 && numeric { "{1.00}" } else if numeric { "1.00" } else { "1" }.to_string())]]);
            if version == 3 && !array && !routines {
                let statements = sql::parse("select nextval('upgraded'); insert into t values(-1)").unwrap();
                let mut stmts = statements.iter();
                assert!(db.execute(stmts.next().unwrap()).unwrap().rows == vec![vec![Some("2".to_string())]]);
                assert!(db.execute(stmts.next().unwrap()).unwrap_err().code == "23514");
            }
            if routines {
                let insert = sql::parse("insert into t values(3) returning x").unwrap();
                let result = db.execute(insert.first().unwrap()).unwrap();
                assert!(result.rows == vec![vec![Some("4".to_string())]]);
            }
            let insert = if routines { "insert into t values(0)" }
                else if array { "insert into t values('{one,NULL}')" }
                else if version == 4 && numeric { "insert into t values('{1.004}')" }
                else if numeric { "insert into t values(1.004)" } else { "insert into t values(1)" };
            let error = db.execute(sql::parse(insert).unwrap().first().unwrap()).unwrap_err();
            assert!(error.code == "23505");
            db.close().unwrap();
        }
    }
}

// Security records share the catalog framing, but have no table-version
// dependency. Role IDs, grantors and target objects are allocator OIDs.
use super::{Engine,grants::{Acl,Grant},roles::{Role,Member,Security},policies::Policy};

impl Writer {
    fn oid(&mut self,id:u32) { self.0.extend_from_slice(&id.to_le_bytes()); }
}

/// Whether an encoded ACL entry (tag 142) protects a database.
pub(super) fn database_acl(bytes:&[u8]) -> bool {
    let mut r=Reader(bytes);
    (|| -> Result<bool,SqlError> {
        if r.byte()?!=142 { return Ok(false); }
        r.byte()?; r.word()?; r.word()?;
        Ok(r.text()?=="database")
    })().unwrap_or(false)
}

impl Security {
    pub fn load(&mut self,id:u32,bytes:&[u8]) -> Result<bool,SqlError> {
        let mut r=Reader(bytes);
        let tag=r.byte()?;
        if matches!(tag,DATABASE|DB_SETTING) { return self.load_database(id,tag,r).map(|_| true); }
        if !(140..=144).contains(&tag) { return Ok(false); }
        let version=r.byte()?;
        if version!=1 && !(tag==140 && version==2) || id<16384 && !(tag==140 && id==10) { return Err(invalid()); }
        match tag {
            140 => {
                let mut role=Role { external:version==2,name:r.text()?,login:r.flag()?,admin:r.flag()?,createdb:r.flag()?,
                    createrole:r.flag()?,inherit:r.flag()?,replication:r.flag()?,bypass:r.flag()?,
                    limit:r.word()? as i32,until:r.text()?,password:r.text()?,config:BTreeMap::new() };
                if role.name.is_empty() || self.id(&role.name).map_or(false,|n|n!=id) ||
                    !role.password.is_empty() && !matches!(auth::Verifier::parse(&role.password),Some(auth::Verifier::Scram(_))) {
                    return Err(invalid());
                }
                for _ in 0..r.short()? { role.config.insert(r.text()?,r.text()?); }
                self.roles.insert(id,role);
            }
            141 => {
                let m=Member { role:r.word()?,member:r.word()?,grantor:r.word()?,admin:r.flag()?,inherit:r.flag()?,set:r.flag()? };
                self.members.insert(id,m);
            }
            142|144 => {
                let mut a=Acl { id,object:r.word()?,owner:r.word()?,kind:r.text()?,schema:r.word()?,
                    defaults:tag==144,explicit:r.flag()?,enabled:r.flag()?,force:r.flag()?,items:Vec::new() };
                for _ in 0..r.short()? {
                    a.items.push(Grant { by:r.word()?,to:r.word()?,right:r.text()?,column:r.text()?,option:r.flag()? });
                }
                let map=if !a.defaults && a.kind=="database" { &mut self.db_acls } else { &mut self.acls };
                if map.insert(a.object,a).is_some() { return Err(invalid()); }
            }
            143 => {
                let mut p=Policy { table:r.word()?,name:r.text()?,command:r.text()?,permissive:r.flag()?,
                    using:r.text()?,check:r.text()?,roles:Vec::new() };
                for _ in 0..r.short()? { p.roles.push(r.word()?); }
                self.policies.insert(id,p);
            }
            _ => return Err(invalid()),
        }
        if !r.0.is_empty() { return Err(invalid()); }
        Ok(true)
    }
}

/// Catalog tag of a database entry (shared partition). Version 1 is keyed
/// by the database OID; version 2 stores the OID after the version byte.
pub(super) const DATABASE: u8 = 200;
/// Catalog tag of a per-database or per-role-in-database setting entry.
pub(super) const DB_SETTING: u8 = 201;

impl Security {
    fn load_database(&mut self,id:u32,tag:u8,mut r:Reader) -> Result<(),SqlError> {
        let version=r.byte()?;
        if version!=1 && !(tag==DATABASE && version==2) { return Err(invalid()); }
        if tag==DATABASE {
            let oid=if version==2 { r.word()? } else { id };
            let d=super::roles::Database { key:id,name:r.text()?,owner:r.word()?,encoding:r.text()?,collate:r.text()?,ctype:r.text()?,
                provider:r.text()?,locale:r.text()?,template:r.flag()?,allow:r.flag()?,limit:r.word()? as i32 };
            if d.name.is_empty() || id==0 || oid==0 || self.databases.values().any(|x| x.name==d.name || x.key==id) { return Err(invalid()); }
            if self.databases.insert(oid,d).is_some() { return Err(invalid()); }
        } else {
            if id<16384 { return Err(invalid()); }
            let mut x=super::roles::DbSetting { database:r.word()?,role:r.word()?,config:Vec::new() };
            for _ in 0..r.short()? { let k=r.text()?; x.config.push((k,r.text()?)); }
            if self.db_settings.insert(id,x).is_some() { return Err(invalid()); }
        }
        if !r.0.is_empty() { return Err(invalid()); }
        Ok(())
    }
}

impl Engine {
    /// Roles, memberships, databases, database ACLs and login settings
    /// belong to the cluster; everything else to the current database.
    fn security_record(&mut self,id:u32,w:Writer) -> Result<(),SqlError> {
        let shared=match w.0.first() {
            Some(140|141|200|201) => true,
            Some(142) => database_acl(&w.0),
            _ => false,
        };
        let tx=self.batch.get_mut().as_mut().ok_or_else(super::no_transaction)?;
        if shared { tx.catalog_put_shared(id,&w.0) } else { tx.catalog_put(id,&w.0) }
    }

    pub(super) fn save_database(&mut self,id:u32) -> Result<(),SqlError> {
        let d=self.sec().databases.get(&id).ok_or_else(invalid)?;
        let key=if d.key==0 { id } else { d.key };
        let mut w=Writer(vec![DATABASE,if key==id {1} else {2}]);
        if key!=id { w.oid(id); }
        w.text(&d.name)?; w.oid(d.owner); w.text(&d.encoding)?; w.text(&d.collate)?; w.text(&d.ctype)?;
        w.text(&d.provider)?; w.text(&d.locale)?; w.flag(d.template); w.flag(d.allow); w.oid(d.limit as u32);
        self.security_record(key,w)
    }

    pub(super) fn save_db_setting(&mut self,id:u32) -> Result<(),SqlError> {
        let x=self.sec().db_settings.get(&id).ok_or_else(invalid)?;
        let mut w=Writer(vec![DB_SETTING,1]);
        w.oid(x.database); w.oid(x.role);
        w.short(x.config.len())?;
        for (k,v) in &x.config { w.text(k)?; w.text(v)?; }
        self.security_record(id,w)
    }

    pub(super) fn save_role(&mut self,id:u32) -> Result<(),SqlError> {
        let r=self.sec().roles.get(&id).ok_or_else(invalid)?;
        let mut w=Writer(vec![140,if r.external {2} else {1}]);
        w.text(&r.name)?;
        for flag in [r.login,r.admin,r.createdb,r.createrole,r.inherit,r.replication,r.bypass] { w.flag(flag); }
        w.oid(r.limit as u32);
        w.text(&r.until)?;
        w.text(&r.password)?;
        w.short(r.config.len())?;
        for (k,v) in &r.config { w.text(k)?; w.text(v)?; }
        self.security_record(id,w)
    }

    pub(super) fn save_member(&mut self,id:u32) -> Result<(),SqlError> {
        let m=self.sec().members.get(&id).ok_or_else(invalid)?;
        let mut w=Writer(vec![141,1]);
        w.oid(m.role); w.oid(m.member); w.oid(m.grantor);
        w.flag(m.admin); w.flag(m.inherit); w.flag(m.set);
        self.security_record(id,w)
    }

    pub(super) fn put_acl(&mut self,mut a:Acl) -> Result<(),SqlError> {
        if a.id==0 {
            // Local definitions and their ACLs share the same undo log.
            let tx=self.batch.get_mut().as_mut().ok_or_else(super::no_transaction)?;
            a.id=if tx.temp.contains(a.object) { tx.temp.create()? } else { tx.catalog_oid()? };
        }
        let mut w=Writer(vec![if a.defaults {144} else {142},1]);
        w.oid(a.object); w.oid(a.owner); w.text(&a.kind)?; w.oid(a.schema);
        w.flag(a.explicit); w.flag(a.enabled); w.flag(a.force);
        w.short(a.items.len())?;
        for g in &a.items {
            w.oid(g.by); w.oid(g.to); w.text(&g.right)?; w.text(&g.column)?; w.flag(g.option);
        }
        self.security_record(a.id,w)?;
        if !a.defaults && a.kind=="database" { self.objects.security.db_acls.insert(a.object,a); }
        else { self.objects.security.acls.insert(a.object,a); }
        Ok(())
    }

    pub(super) fn put_policy(&mut self,id:u32,p:Policy) -> Result<(),SqlError> {
        let mut w=Writer(vec![143,1]);
        w.oid(p.table); w.text(&p.name)?; w.text(&p.command)?; w.flag(p.permissive);
        w.text(&p.using)?; w.text(&p.check)?;
        w.short(p.roles.len())?;
        for &role in &p.roles { w.oid(role); }
        self.security_record(id,w)?;
        self.objects.security.policies.insert(id,p);
        Ok(())
    }
}
