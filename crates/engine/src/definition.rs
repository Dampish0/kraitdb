//! Versioned catalog entries, keyed by heap OID. Defaults are syntax trees:
//! preserve literal spelling and defer evaluation (including errors) to use.
//! All lengths are checked before reading. Never allocate from a stored count.

use super::{alter, ColumnDef, SqlError, Table, Type, MAX_COLUMNS};
use sql::{BinaryOp, Expr, ExprKind, TypeName, UnaryOp, WhenClause};
use std::collections::{BTreeMap, BTreeSet};
use store::Txn;

const VERSION: u8 = 2;

fn invalid() -> SqlError {
    SqlError::new("XX001", "invalid table definition in Krait catalog".to_string())
}

fn large() -> SqlError {
    SqlError::new("54000", "table definition too large".to_string())
}

pub(super) fn load(tx: &Txn, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<BTreeMap<String, Table>, SqlError> {
    let mut tables = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (oid, bytes) in tx.catalog_scan()? {
        let mut table = Reader(&bytes).table(oid)?;
        table.rebuild_keys(tx, cancel)?;
        if !seen.insert(oid) || tables.insert(table.name.clone(), table).is_some() {
            return Err(invalid());
        }
    }
    Ok(tables)
}

impl Table {
    pub fn save(&self, tx: &mut Txn) -> Result<(), SqlError> {
        let mut w = Writer(vec![VERSION]);
        w.text(&self.name)?;
        w.text(self.key_name.as_deref().unwrap_or(""))?;
        w.short(self.columns.len())?;
        for c in &self.columns {
            w.text(&c.name)?;
            w.short(c.ty.oid() as usize)?;
            w.0.extend_from_slice(&c.typmod().to_le_bytes());
            w.flag(c.not_null);
            w.optional(c.default.as_ref(), sql::MAX_HEIGHT)?;
        }
        w.short(self.primary_key.len())?;
        for &i in &self.primary_key { w.short(i)?; }
        tx.catalog_put(self.oid, &w.0)
    }
}

struct Writer(Vec<u8>);

impl Writer {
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
            // The default binder disallows columns, subqueries and DEFAULT.
            _ => return Err(invalid()),
        }
        Ok(())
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

    fn table(&mut self, oid: u32) -> Result<Table, SqlError> {
        let version = self.byte()?;
        if version != 1 && version != VERSION { return Err(invalid()); }
        let name = self.text()?;
        let key = self.text()?;
        let key_name = if key.is_empty() { None } else { Some(key) };
        let count = self.short()?;
        if name.is_empty() || count > MAX_COLUMNS { return Err(invalid()); }
        let mut columns = Vec::new();
        let mut names = BTreeSet::new();
        for _ in 0..count {
            let name = self.text()?;
            if name.is_empty() || !names.insert(name.clone()) { return Err(invalid()); }
            let ty = match self.short()? {
                16 => Type::Bool, 20 => Type::Int8, 23 => Type::Int4, 25 => Type::Text,
                701 => Type::Float8, 1042 => Type::Bpchar, 1043 => Type::Varchar,
                oid if version == VERSION => Type::extended(oid as u32).ok_or_else(invalid)?,
                _ => return Err(invalid()),
            };
            let mut buf = [0; 4];
            buf.copy_from_slice(self.take(4)?);
            let max_length = match i32::from_le_bytes(buf) {
                -1 => None,
                n if n >= 4 && ty == Type::Numeric => {
                    let raw = (n - 4) as usize;
                    let (p, s) = crate::bind::precision(raw);
                    if !(1..=1000).contains(&p) || s.abs() > 1000 || raw & 0xf800 != 0 { return Err(invalid()); }
                    Some(raw)
                }
                n if n >= 5 && n <= 10485764 && matches!(ty, Type::Bpchar | Type::Varchar) =>
                    Some((n - 4) as usize),
                _ => return Err(invalid()),
            };
            let not_null = self.flag()?;
            let default = if self.flag()? { Some(self.expr(sql::MAX_HEIGHT)?) } else { None };
            let c = ColumnDef { name, ty, max_length, not_null, default };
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
        if !self.0.is_empty() || (primary_key.is_empty() && key_name.is_some()) { return Err(invalid()); }
        Ok(Table { oid, name, columns, key_name, primary_key, keys: BTreeSet::new() })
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
                "#-" | "@?" | "@@" | "~" | "~*" | "!~" | "!~*") => Ok(Other(s.to_string())),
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
                let type_name = TypeName { name, modifiers, position: 0 };
                Cast { type_name, operand: self.boxed(d)? }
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

    #[test]
    fn version_one_catalog() {
        // t(x int4), no default or primary key.
        let b = [1,1,0,b't',0,0,1,0,1,0,b'x',23,0,255,255,255,255,0,0,0,0];
        assert!(Reader(&b).table(100).is_ok());
    }
}
