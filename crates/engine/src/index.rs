//! Constraint ownership, relation naming and transactional index maintenance.
use super::*;
use store::Tid;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Owner { None, Primary, Unique }

#[derive(Clone)]
pub(super) struct Index {
    pub extra: Extra,
    pub oid: u32,
    pub keys: Vec<usize>,
    pub spec: btree::Spec,
    pub owner: Owner,
}

/// Reserved ordinal for a key supplied by an expression.
pub(super) const EXPR: usize = 65535;

#[derive(Clone,Default)]
pub(super) struct Extra {
    pub expressions: BTreeMap<usize,(sql::Expr,Bound)>,
    pub predicate: Option<(sql::Expr,Bound)>,
    pub include: Vec<usize>,
    pub options: sql::KeyOptions,
    pub fillfactor: Option<i64>,
    /// `WITH (deduplicate_items = ...)` of a btree, kept and not acted on.
    pub deduplicate: Option<parameters::Deduplicate>,
    /// `CLUSTER ON` this index: recorded, the rows are not reordered.
    pub clustered: bool,
    /// `REPLICA IDENTITY USING INDEX` this index.
    pub replica: bool,
    /// Left by a failed CREATE INDEX CONCURRENTLY: written to, never read.
    pub invalid: bool,
    /// Keys written with `COLLATE`, by position.
    pub collations: BTreeMap<usize,u32>,
    /// Btree operator classes written that are not the default, by key position.
    pub classes: BTreeMap<usize,u32>,
    /// Hash, GIN or GiST definition; None for btree.
    pub access: Option<std::sync::Arc<methods::Access>>,
    /// The index of the partitioned table that this one is a part of, by name.
    pub parent: Option<String>,
}

fn invalid() -> SqlError {
    SqlError::new("XX001", "index does not match heap".to_string())
}

impl Index {
    /// Btree keys that must be distinct. A general exclusion constraint
    /// is owned but checked by `exclusion`.
    pub fn unique(&self) -> bool { self.extra.access.is_none() && (self.spec.unique || self.owner != Owner::None) }

    /// Whether it was declared UNIQUE, though an invalid one enforces nothing.
    pub fn declared_unique(&self) -> bool { self.unique() || self.extra.invalid }

    pub fn eligible(&self) -> bool {
        !self.extra.invalid && self.extra.predicate.is_none() && self.extra.expressions.is_empty() && !self.extra.options.exclude
            && self.extra.access.is_none()
    }

    /// The tree's physical key: a btree's logical key, or one per access method entry.
    fn physical(&self, table: &Table, key: &[Value]) -> Result<Vec<Row>,SqlError> {
        match &self.extra.access {
            None => Ok(vec![key.to_vec()]),
            Some(access) => access.entries(&methods::types(table,self),key),
        }
    }

    pub fn matches(&self,n:usize,b:&Bound) -> bool {
        if let Some((_,key)) = self.extra.expressions.get(&n) { return b == key; }
        access::column(b) == self.keys.get(n).copied()
    }

    /// Require every predicate conjunct. The heap still rechecks the query.
    pub fn implied(&self,terms:&[&Bound]) -> bool {
        self.extra.predicate.as_ref().map_or(true,|(_,predicate)|
            access::terms(Some(predicate)).iter().all(|term|terms.contains(term)))
    }

    /// Whether a key takes a user function, which runs statements of its own
    /// and so can't be evaluated while the transaction is borrowed.
    pub fn routines(&self) -> bool {
        self.extra.expressions.values().chain(&self.extra.predicate).any(|(e,_)|!literals::calls(e).is_empty())
    }

    /// Every stored row's key.
    fn visit(&self,db:&Engine,table:&Table,mut each:impl FnMut(Tid,Row) -> Result<(),SqlError>) -> Result<(),SqlError> {
        if self.routines() {
            let rows = table.scan(&db.tx()?,db.cancel.as_deref())?;
            for (tid,row) in rows {
                db.check_cancel()?;
                if let Some(key) = self.key(db,&row)? { each(tid,key)?; }
            }
            return Ok(());
        }
        db.tx()?.visit(table.oid,|tid,row| {
            params::check_cancel(db.cancel.as_deref())?;
            if let Some(key) = self.key(db,&row)? { each(tid,key)?; }
            Ok(true)
        })
    }

    pub fn key(&self,db:&Engine,row:&[Value]) -> Result<Option<Row>,SqlError> {
        if let Some((_,p)) = &self.extra.predicate {
            if !is_true(&eval(&Execution::new(db),p,row,&[])?) { return Ok(None); }
        }
        let mut values = Vec::new();
        for (n,&i) in self.keys.iter().enumerate() {
            if let Some((_,b)) = self.extra.expressions.get(&n) {
                values.push(eval(&Execution::new(db),b,row,&[])?);
            } else { values.push(row.get(i).ok_or_else(invalid)?.clone()); }
        }
        Ok(Some(values))
    }

    fn duplicate(&self, table: &Table, key: &[Value], db: &Engine, building: bool, visible:&Visibility) -> SqlError {
        let message = if building {
            format!("could not create unique index \"{}\"", self.spec.name)
        } else {
            format!("duplicate key value violates unique constraint \"{}\"", self.spec.name)
        };
        if !visible.key(&self.keys) {
            let err = if self.extra.options.exclude {
                SqlError::new("23P01",format!("conflicting key value violates exclusion constraint \"{}\"",self.spec.name))
            } else { SqlError::new("23505",message) };
            return err.with_constraint(db.space_name(table.schema),&table.name,&self.spec.name);
        }
        let names = system::index_columns(db,table,self,false,true);
        let values: Vec<_> = key.iter().map(|v| db.settings.format(v).unwrap_or_else(||"null".to_string())).collect();
        if self.extra.options.exclude {
            let item = format!("({})=({})",names.join(", "),values.join(", "));
            return SqlError::new("23P01",format!("conflicting key value violates exclusion constraint \"{}\"",self.spec.name))
                .with_constraint(db.space_name(table.schema),&table.name,&self.spec.name)
                .with_detail(format!("Key {} conflicts with existing key {}.",item,item));
        }
        let reason = if building { "is duplicated" } else { "already exists" };
        SqlError::new("23505", message).with_constraint(db.space_name(table.schema),&table.name,&self.spec.name)
            .with_detail(format!("Key ({})=({}) {}.", names.join(", "), values.join(", "), reason))
    }

    /// Keep only sort bytes, projected keys and row locators during construction.
    fn entries(&self, table: &Table, db: &Engine, visible:&Visibility) -> Result<Vec<(Vec<u8>, Tid, Row)>, SqlError> {
        let mut entries = Vec::new();
        self.visit(db, table, |tid, key| {
            for physical in self.physical(table,&key)? {
                entries.push((self.spec.key(&physical)?, tid, physical));
            }
            Ok(())
        })?;
        entries.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        params::check_cancel(db.cancel.as_deref())?;
        if self.unique() {
            for (prev, next) in entries.iter().zip(entries.iter().skip(1)) {
                if prev.0 == next.0 && (self.extra.options.nulls_equal || !next.2.iter().any(Value::is_null)) {
                    return Err(self.duplicate(table, &prev.2, db, true,visible));
                }
            }
        }
        // An index build can report a duplicate before ALTER validates NOT NULL.
        if self.owner == Owner::Primary {
            for (_, _, key) in &entries {
                for (value, &i) in key.iter().zip(&self.keys) {
                    if value.is_null() {
                        return Err(db.contains_null(table,&table.columns.get(i).ok_or_else(invalid)?.name));
                    }
                }
            }
        }
        Ok(entries)
    }

    pub fn validate_unique(&self,db:&Engine,t:&Table) -> Result<(),SqlError> {
        if self.extra.access.is_some() { return exclusion::validate(db,t,self,false); }
        let mut seen = BTreeSet::new();
        let mut check = |row:&[Value]| {
            db.check_cancel()?;
            if let Some(key) = self.key(db,row)? {
                if (self.extra.options.nulls_equal || !key.iter().any(Value::is_null)) && !seen.insert(self.spec.key(&key)?) {
                    return Err(self.duplicate(t,&key,db,false,&db.visibility(t,&[])));
                }
            }
            Ok(true)
        };
        let mut rows = Vec::new();
        {
            let current = db.tx()?;
            let latest = current.constraint_view(t.oid)?;
            let tx = latest.as_ref().unwrap_or(&current);
            if !self.routines() { return tx.visit(t.oid,|_,row|check(&row)); }
            tx.visit(t.oid,|_,row| { rows.push(row); Ok(true) })?;
        }
        for row in rows { check(&row)?; }
        Ok(())
    }

    /// Opt-in startup audit compares exact (encoded key,TID) pairs, including NULLs.
    pub fn check(&self, table: &Table, db:&Engine) -> Result<(), SqlError> {
        db.tx()?.check_index(self.oid)?;
        let mut entries = self.entries(table, db, &Visibility::default())?.into_iter();
        let tx = db.tx()?;
        tx.range(self.oid, btree::Bound::Unbounded, btree::Bound::Unbounded, btree::Direction::Forward, |k, t| {
            let (key, tid, _) = entries.next().ok_or_else(invalid)?;
            if k != key || t != tid { return Err(invalid()); }
            Ok(true)
        })?;
        if entries.next().is_some() { return Err(invalid()); }
        Ok(())
    }
}

/// A row and its key in each index, or `None` where a predicate leaves it
/// out. Made before the transaction is borrowed for writing: a user function
/// in a key runs statements of its own.
pub struct Keyed<'a> {
    pub row: &'a [Value],
    keys: Vec<Option<Row>>,
}

impl Table {
    pub fn keyed<'a>(&self,db:&Engine,row:&'a [Value]) -> Result<Keyed<'a>,SqlError> {
        Ok(Keyed { row,keys:self.indexes.iter().map(|x|x.key(db,row)).collect::<Result<_,_>>()? })
    }

    /// Serialize contenders on comparable encoded keys. Reserve deleted
    /// keys as well, so an inserter waits for commit or abort of a delete.
    pub fn reserve_keys(&self,tx:&Txn,db:&Engine,old:Option<&Keyed>,new:Option<&Keyed>) -> Result<(),SqlError> {
        if !tx.private_writer() { return Ok(()); }
        let mut keys = BTreeSet::new();
        for row in old.into_iter().chain(new) {
            for (index,key) in self.indexes.iter().zip(&row.keys) {
                let Some(key) = key.as_ref().filter(|_|index.unique()) else { continue; };
                if index.extra.options.nulls_equal || !key.iter().any(Value::is_null) {
                    keys.insert((index.oid,index.spec.key(key)?));
                }
            }
        }
        for (oid,key) in keys { tx.reserve(oid,key)?; }
        if let Some(old) = old {
            for (index,key) in self.indexes.iter().zip(&old.keys) {
                let Some(access) = &index.extra.access else { continue; };
                if !index.extra.options.exclude { continue; }
                if let Some(key) = key { exclusion::release(db,tx,index,access,key)?; }
            }
        }
        Ok(())
    }

    pub fn edit_indexes(&self, tx: &mut Txn, tid: Tid, row: &Keyed, insert: bool, db: &Engine,visible:&Visibility) -> Result<(), SqlError> {
        for (index,key) in self.indexes.iter().zip(&row.keys) {
            let Some(key) = key else { continue; };
            if let Some(access) = &index.extra.access {
                if insert && index.extra.options.exclude { exclusion::insert(db,tx,self,index,access,key,visible)?; }
                for physical in index.physical(self,key)? {
                    if !tx.membership(self.oid,index.oid,&physical,tid,insert)? { return Err(invalid()); }
                }
                continue;
            }
            if insert && index.spec.unique && (tx.private_writer() || index.extra.options.nulls_equal)
                && (index.extra.options.nulls_equal || !key.iter().any(Value::is_null)) {
                let mut found = false;
                let latest = tx.constraint_view(self.oid)?;
                latest.as_ref().unwrap_or(tx).range(index.oid,btree::Bound::Included(key),btree::Bound::Included(key),
                    btree::Direction::Forward,|_,_| { found = true; Ok(false) })?;
                if found { return Err(index.duplicate(self,key,db,false,visible)); }
            }
            if !tx.membership(self.oid,index.oid, key, tid, insert)? {
                if insert { return Err(index.duplicate(self, key, db, false,visible)); }
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub fn drop_constraint(&mut self, tx: &mut Txn, name: &str) -> Result<(), SqlError> {
        let i = self.indexes.iter().position(|x| x.owner != Owner::None && x.spec.name == name)
            .ok_or_else(|| SqlError::new("42704",
                format!("constraint \"{}\" of relation \"{}\" does not exist", name, self.name)))?;
        let index = self.indexes.remove(i);
        self.comments.remove(&(index.oid,0));
        if index.owner == Owner::Primary {
            self.primary_key.clear();
            self.key_name = None;
        }
        tx.drop_relation(index.oid)
    }
}

impl Engine {
    /// Each partition's index knows only its own keys, so a unique key of a
    /// partitioned table must tell the partitions apart.
    fn guard_unique(&self, table: &Table, order: &[(usize,bool,bool)], unique: bool, owner: Owner, extra: &Extra) -> Result<(),SqlError> {
        let Some(key) = &table.part.key else { return Ok(()); };
        if extra.options.exclude {
            return Err(SqlError::new("0A000","exclusion constraints are not supported on partitioned tables".to_string()));
        }
        if !unique { return Ok(()); }
        let word = if owner == Owner::Primary { "PRIMARY KEY" } else { "UNIQUE" };
        for p in &key.parts {
            if p.expr.is_some() {
                return Err(SqlError::new("0A000",format!("unsupported {} constraint with partition key definition",word))
                    .with_detail(format!("{} constraints cannot be used when partition keys include expressions.",word)));
            }
            if !order.iter().any(|o| o.0 == p.slot) {
                let column = table.columns.get(p.slot).map_or("",|c| c.name.as_str());
                return Err(SqlError::new("0A000","unique constraint on partitioned table must include all partitioning columns".to_string())
                    .with_detail(format!("{} constraint on table \"{}\" lacks column \"{}\" which is part of the partition key.",word,table.name,column)));
            }
        }
        Ok(())
    }
}

fn fillfactor(n: i64) -> Result<i64,SqlError> {
    if (10..=100).contains(&n) { return Ok(n); }
    Err(SqlError::new("22023",format!("value {} out of bounds for option \"fillfactor\"",n))
        .with_detail("Valid values are between \"10\" and \"100\".".to_string()))
}

/// Reserve space for the suffix and clip both identifiers at UTF-8 boundaries.
pub(super) fn generated(table: &str, columns: &str, suffix: &str) -> String {
    let mut a = table.to_string();
    let mut b = columns.to_string();
    let extra = suffix.len().saturating_add(if b.is_empty() { 1 } else { 2 });
    while a.len().saturating_add(b.len()).saturating_add(extra) > 63 {
        if a.len() > b.len() { a.pop(); } else { b.pop(); }
    }
    if b.is_empty() { format!("{}_{}", a, suffix) } else { format!("{}_{}_{}", a, b, suffix) }
}

impl Engine {
    pub fn relation_exists(&self, schema: u32, name: &str) -> bool {
        let key = namespace::key(schema,name);
        self.objects.sequences.contains_key(&key) || self.tables.contains_key(&key) || self.virtuals.get(&key).map_or(false,|t| !self.extension_hidden(&t.name)) ||
            self.tables.values().any(|t| t.schema == schema && t.indexes.iter().any(|x| x.spec.name == name))
    }

    /// Old text arrays lack dimension tie breakers. DML's small keys used
    /// int4 tuples and trees. Upgrade the heap and all affected trees under
    /// the startup transaction, before a client can see the new types.
    pub(super) fn upgrade_keys(&mut self) -> Result<(), SqlError> {
        if !self.tables.values().any(|t| t.columns.iter().any(|c| c.small) || t.indexes.iter().any(|i|
            i.spec.columns.iter().any(|c| c.ty == Type::Array(25)))) { return Ok(()); }
        let records = self.tx()?.catalog_scan()?;
        for (oid,bytes) in records {
            if !crate::definition::legacy_keys(oid,&bytes)? { continue; }
            let mut table = self.tables.of(oid).cloned().ok_or_else(invalid)?;
            let small:Vec<_> = table.columns.iter().enumerate().filter(|(_,c)| c.small).map(|(i,_)| i).collect();
            let mut changed = !small.is_empty();
            if changed {
                let rows = table.scan(&self.tx()?,None)?;
                let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                for (tid,mut row) in rows {
                    for &slot in &small {
                        let value = row.get_mut(slot).ok_or_else(invalid)?;
                        if let Value::Int4(n) = value {
                            *value = Value::Int2(i16::try_from(*n).map_err(|_| invalid())?);
                        } else if !value.is_null() { return Err(invalid()); }
                    }
                    tx.update(table.oid,tid,&row)?;
                }
                for &slot in &small {
                    let c = table.columns.get_mut(slot).ok_or_else(invalid)?;
                    c.ty = Type::Int2;
                    c.small = false;
                }
                // Updating a heap row can change its TID, including in
                // indexes that do not contain the converted key.
                for index in &mut table.indexes {
                    for (slot,col) in index.keys.iter().zip(&mut index.spec.columns) {
                        if small.contains(slot) { col.ty = Type::Int2; }
                    }
                }
            }
            for (i,index) in table.indexes.clone().into_iter().enumerate() {
                if small.is_empty() && !index.spec.columns.iter().any(|c| c.ty == Type::Array(25)) { continue; }
                let entries = index.entries(&table,self,&Visibility::default())?;
                let rows: Vec<_> = entries.into_iter().map(|(_,tid,key)| (key,tid)).collect();
                let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                let tree = tx.build_index(index.spec.clone(),&rows)?;
                tx.drop_relation(index.oid)?;
                if let Some(comment) = table.comments.remove(&(index.oid,0)) {
                    table.comments.insert((tree,0),comment);
                }
                table.indexes.get_mut(i).ok_or_else(invalid)?.oid = tree;
                changed = true;
            }
            if changed {
                table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
                self.tables.insert(table.key(),table);
            }
        }
        Ok(())
    }

    pub fn primary(&mut self, table: &mut Table,mode:Option<bool>,include:&[sql::Ident]) -> Result<(), SqlError> {
        let include = key_positions(table,include)?;
        let keys = table.primary_key.iter().map(|&i| (i, false, false)).collect();
        self.build(table, table.key_name.clone(), keys, true, Owner::Primary,Extra { options:sql::KeyOptions {mode,..sql::KeyOptions::default()},include,..Extra::default() })
    }

    pub fn unique(&mut self, table: &mut Table, name: Option<String>, ids: &[sql::Ident],options:&sql::KeyOptions) -> Result<(), SqlError> {
        let mut keys = Vec::new();
        let mut expressions = BTreeMap::new();
        // With an expression among them the elements are the keys, not `ids`.
        for element in &options.elements {
            let i = if let ExprKind::Column {table:None,name} = &element.kind {
                table.column_index(name).ok_or_else(|| SqlError::new("42703",
                    format!("column \"{}\" named in key does not exist", name)))?
            } else {
                expressions.insert(keys.len(),self.settled(table,element,"index expression")?);
                EXPR
            };
            keys.push((i,false,false));
        }
        for id in ids.iter().filter(|_| options.elements.is_empty()) {
            let i = table.column_index(&id.name).ok_or_else(|| {
                let message = format!("column \"{}\" named in key does not exist", id.name);
                if options.exclude { SqlError::new("42703",message) } else { SqlError::at("42703",message,id.position) }
            })?;
            if keys.contains(&(i, false, false)) && !options.exclude {
                return Err(SqlError::at("42701", format!("column \"{}\" appears twice in unique constraint", id.name), id.position));
            }
            keys.push((i, false, false));
        }
        let include = key_positions(table,&options.include).map_err(|mut e| { if options.exclude { e.position = None; } e })?;
        let mut extra = Extra { options:options.clone(),include,expressions,..Extra::default() };
        extra.options.include.clear();
        extra.options.elements.clear();
        if let Some(spec) = extra.options.access.take() {
            let mut columns = Vec::new();
            let mut declared = Vec::new();
            for (n,&(i,_,_)) in keys.iter().enumerate() {
                let (ty,domain) = match extra.expressions.get(&n) {
                    Some((_,b)) => (b.ty,b.wire().unwrap_or(0)),
                    None => table.columns.get(i).map(|c| (c.ty,c.domain)).ok_or_else(invalid)?,
                };
                columns.push((ty,false,false));
                declared.push(builtin_domains::gin_input(domain,ty));
            }
            self.user_range_method(&spec,&columns)?;
            let resolved = methods::resolve(&spec,&columns,&declared,false,!extra.include.is_empty(),self.class_extensions())?;
            if let Some(a) = &resolved { self.classes_reached(&spec,a)?; }
            if resolved.is_none() { parameters::class_parameters(&spec)?; }
            if let Some(a) = &resolved { methods::check_enums(self,&spec,a,&columns)?; }
            extra.classes = self.btree_classes(&spec,&columns)?;
            if let Some(e) = &spec.predicate {
                extra.predicate = Some(self.settled(table,e,"index predicate")?);
            }
            match resolved {
                Some(access) => extra.access = Some(std::sync::Arc::new(access)),
                None => for (k,v) in &spec.options {
                    if k != "fillfactor" { return Err(SqlError::new("22023",format!("unrecognized parameter \"{}\"",k))); }
                    let n = v.parse::<i64>().map_err(|_| SqlError::new("22023",format!("invalid value for integer option \"fillfactor\": {}",v)))?;
                    extra.fillfactor = Some(fillfactor(n)?);
                },
            }
        }
        self.build(table, name, keys, true, Owner::Unique,extra)
    }

    fn btree_classes(&self, spec: &sql::Access, columns: &[(Type,bool,bool)]) -> Result<BTreeMap<usize,u32>,SqlError> {
        let types: Vec<_> = columns.iter().map(|c| c.0).collect();
        syscat::methods::btree_classes(spec,&types,self.class_extensions())
    }

    /// The names PostgreSQL gives the columns of an index, the `INCLUDE`
    /// ones after the keys: a number tells a repeated name apart.
    pub(super) fn key_names(&self, table: &Table, keys: &[usize], extra: &Extra) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for (n,&i) in keys.iter().chain(&extra.include).enumerate() {
            let name = match extra.expressions.get(&n) {
                Some((e,_)) => match &e.kind {
                    ExprKind::Function {name,..} if !name.starts_with('#') || name.starts_with(sql::lexer::PIN) =>
                        crate::json_sql::label(name).map_or_else(|| self.called_name(name),String::from),
                    _ => match bind::column_name(e) { x if x == "?column?" => "expr".to_string(), x => self.called_name(&x) },
                },
                None => table.columns.get(i).map(|c| c.name.clone()).unwrap_or_default(),
            };
            let mut unique = name.clone();
            let mut serial = 0u32;
            while names.contains(&unique) {
                serial = serial.saturating_add(1);
                unique = format!("{}{}",name,serial);
            }
            names.push(unique);
        }
        names
    }

    pub(super) fn build(&mut self, table: &mut Table, name: Option<String>, order: Vec<(usize, bool, bool)>,
        unique: bool, owner: Owner, extra:Extra) -> Result<(), SqlError> {
        self.guard_unique(table,&order,unique,owner,&extra)?;
        if order.len().saturating_add(extra.include.len()) > 32 { return Err(SqlError::new("54011", "cannot use more than 32 columns in an index".to_string())); }
        let mut keys = Vec::new();
        let mut columns = Vec::new();
        let general = extra.access.is_some();
        for (i, desc, nulls_first) in order {
            if let Some((_,b)) = extra.expressions.get(&keys.len()) {
                keys.push(EXPR);
                columns.push(btree::Column {ty:b.ty,desc,nulls_first});
                continue;
            }
            let c = table.columns.get(i).ok_or_else(invalid)?;
            if !general && (matches!(c.ty, Type::Json | Type::JsonPath | Type::Xid | Type::Xml) || c.ty.geo().is_some()) {
                return Err(SqlError::new("42704", format!(
                    "data type {} has no default operator class for access method \"btree\"", c.ty.name())));
            }
            keys.push(i);
            columns.push(btree::Column { ty: c.ty, desc, nulls_first });
        }
        // PostgreSQL's names for indexes and UNIQUE constraints have the INCLUDE columns too.
        let labels = if owner == Owner::Primary { Vec::new() } else { self.key_names(table,&keys,&extra) };
        let taken = |n: &str| (owner != Owner::None && table.rules.iter().any(|r| r.name==n)) || n == table.name || self.relation_exists(table.schema,n) || table.indexes.iter().any(|x| x.spec.name == n);
        let name = match name {
            Some(n) if taken(&n) => return Err(SqlError::new("42P07", format!("relation \"{}\" already exists", n))),
            Some(n) => n,
            None => {
                let base = match owner { Owner::Primary => "pkey", Owner::Unique if extra.options.exclude => "excl", Owner::Unique => "key", Owner::None => "idx" };
                let label = labels.join("_");
                let mut n = generated(&table.name, &label, base);
                let mut serial = 0u32;
                while taken(&n) {
                    serial = serial.checked_add(1).ok_or_else(invalid)?;
                    n = generated(&table.name, &label, &format!("{}{}", base, serial));
                }
                n
            }
        };
        if owner == Owner::Primary { table.key_name = Some(name.clone()); }
        // Deferred checks allow transient duplicates in a non-unique physical tree.
        let columns = match &extra.access {
            Some(access) => access.spec(&columns.iter().map(|c| c.ty).collect::<Vec<_>>()),
            None => columns,
        };
        let spec = btree::Spec { name, unique:unique && extra.options.mode.is_none() && !general, columns };
        let mut index = Index { extra, spec, oid: 0, owner, keys };
        // Checking one row computes the keys of others inside the write.
        if general && index.routines() {
            return Err(SqlError::new("0A000","exclusion constraints on user-defined functions are not supported".to_string()));
        }
        let entries = self.maintaining(table.oid, |db| index.entries(table, db, &db.visibility(table,&[])))?;
        let rows: Vec<_> = entries.into_iter().map(|(_, tid, key)| (key, tid)).collect();
        // Like PostgreSQL, building an index is one sequential scan of the table.
        self.counters.scan_now(table.oid, crate::settings::micros().unwrap_or(0), i64::try_from(rows.len()).unwrap_or(i64::MAX));
        let cancel = self.cancel.clone();
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        index.oid = if table.schema == temporary::TEMP { tx.temp.build(index.spec.clone(),&rows)? }
            else { tx.index_heap(table.oid, index.spec.clone(), &rows, || params::check_cancel(cancel.as_deref()))? };
        if general && index.extra.options.exclude { exclusion::validate(self,table,&index,true)?; }
        table.indexes.push(index);
        Ok(())
    }

    pub fn create_index(&mut self, s: &sql::CreateIndex) -> Result<QueryResult, SqlError> {
        let mut table = self.ddl_table(&s.table)?.clone();
        self.require_owner(table.oid,"table",&table.name)?;
        self.guard_events(&table,"CREATE INDEX")?;
        if table.kind() == "view" {
            return Err(SqlError::new("42809",format!("cannot create index on relation \"{}\"",table.name))
                .with_detail("This operation is not supported for views.".to_string()));
        }
        if s.concurrently && table.part.key.is_some() {
            return Err(SqlError::new("0A000",format!("cannot create index on partitioned table \"{}\" concurrently",table.name)));
        }
        let result = QueryResult::command("CREATE INDEX".to_string());
        if let Some(name) = &s.name {
            if s.if_not_exists && self.relation_exists(table.schema,name) {
                return Ok(result.with_notice("NOTICE", SqlError::new("42P07",
                    format!("relation \"{}\" already exists, skipping", name))));
            }
        }
        let mut keys = Vec::new();
        let mut extra = Extra::default();
        extra.options.nulls_equal = s.nulls_equal;
        let mut columns = Vec::new();
        let mut declared = Vec::new();
        for (e,desc,first) in &s.columns {
            let collate = collations::explicit(e,1).map(|(name,at)| (name.to_string(),at));
            let e = e.uncollated_ref();
            let i = if let ExprKind::Column {name,..} = &e.kind {
                if crate::system_columns::is_name(name) {
                    return Err(SqlError::new("0A000","index creation on system columns is not supported".to_string()));
                }
                table.column_index(name).ok_or_else(||SqlError::new("42703",format!("column \"{}\" does not exist",name)))?
            } else {
                extra.expressions.insert(keys.len(),self.settled(&table,e,"index expression")?);
                EXPR
            };
            let (ty,domain) = match extra.expressions.get(&keys.len()) {
                Some((_,b)) => (b.ty,b.wire().unwrap_or(0)),
                None => table.columns.get(i).map(|c| (c.ty,c.domain)).ok_or_else(invalid)?,
            };
            declared.push(builtin_domains::gin_input(domain,ty));
            if let Some((name,at)) = collate {
                if !collations::collatable(ty) { return Err(SqlError::new("42804",format!("collations are not supported by type {}",self.type_name(ty)))); }
                extra.collations.insert(keys.len(),self.collation_oid(&name).map_err(|e| e.or_at(at))?);
            }
            columns.push((ty,*desc,*first));
            keys.push((i,*desc,*first));
        }
        let btree_only = |a: &sql::Access| a.method == "btree" && a.opclasses.iter().all(Option::is_none);
        if let Some(spec) = s.access.as_ref().filter(|a| !btree_only(a)) {
            self.user_range_method(spec,&columns)?;
            let resolved = methods::resolve(spec,&columns,&declared,s.unique || s.nulls_equal,!s.include.is_empty(),self.class_extensions())?;
            if let Some(a) = &resolved { self.classes_reached(spec,a)?; }
            if let Some(a) = &resolved { methods::check_enums(self,spec,a,&columns)?; }
            extra.access = resolved.map(std::sync::Arc::new);
            extra.classes = self.btree_classes(spec,&columns)?;
            if extra.access.is_none() { parameters::class_parameters(spec)?; }
        }
        match s.access.as_ref().filter(|a| a.method == "btree") {
            Some(spec) => (extra.fillfactor,extra.deduplicate) = parameters::btree(&spec.options)?,
            None if extra.access.is_none() => extra.fillfactor = s.fillfactor.map(fillfactor).transpose()?,
            None => {}
        }
        if let Some(e) = &s.predicate {
            extra.predicate = Some(self.settled(&table,e,"index predicate")?);
        }
        for id in &s.include {
            let i = table.column_index(&id.name).ok_or_else(||SqlError::new("42703",format!("column \"{}\" does not exist",id.name)))?;
            extra.include.push(i);
        }
        let mut failed = None;
        if s.concurrently && s.unique {
            let mut built = table.clone();
            match self.build(&mut built, s.name.clone(), keys.clone(), true, Owner::None,extra.clone()) {
                Ok(()) => table = built,
                // PostgreSQL has committed the index by then: it stays, invalid.
                Err(e) if e.code == "23505" => {
                    extra.invalid = true;
                    self.build(&mut table, s.name.clone(), keys, false, Owner::None,extra)?;
                    failed = Some(e);
                }
                Err(e) => return Err(e),
            }
        } else {
            self.build(&mut table, s.name.clone(), keys, s.unique, Owner::None,extra)?;
        }
        let key = table.key();
        self.keep_table(table)?;
        if !s.only { self.spread(&key)?; }
        self.failed_build = failed;
        Ok(result)
    }

    pub fn drop_index(&mut self, s: &DropTable) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("DROP INDEX".to_string());
        for id in &s.names {
            if let Err(e) = self.known_schema(id) {
                let Some(skipped) = self.schema_skipped(id).filter(|_| s.if_exists) else { return Err(e); };
                result = result.with_notice("NOTICE", skipped);
                continue;
            }
            let schema = self.resolve_schema(id);
            namespace::allow(schema)?;
            let name = &id.name;
            if self.tables.contains_key(&namespace::key(schema,name)) {
                return Err(SqlError::new("42809", format!("\"{}\" is not an index", name)));
            }
            self.guard_index(schema,name)?;
            let mut parts = Vec::new();
            if let Some((t,x)) = self.tables.values().filter(|t| t.schema == schema).find_map(|t| t.indexes.iter().find(|x| &x.spec.name == name).map(|x| (t,x))) {
                if let Some(parent) = &x.extra.parent {
                    let mut e = SqlError::new("2BP01",format!("cannot drop index {} because index {} requires it",name,parent));
                    e.hint = Some(format!("You can drop index {} instead.",parent));
                    return Err(e);
                }
                if x.owner == Owner::None {
                    let mut work = vec![(t.clone(),name.clone())];
                    while let Some((t,n)) = work.pop() {
                        for (child,n) in self.attached(&t,&n) { parts.push((child.key(),n.clone())); work.push((child,n)); }
                    }
                }
            }
            if let Some(t)=self.tables.values().find(|t|t.schema==schema && t.indexes.iter().any(|x|&x.spec.name==name)) {
                self.require_owner(t.oid,"index",name)?;
            }
            let found = self.tables.values_mut().find_map(|t| {
                if t.schema != schema { return None; }
                let i = t.indexes.iter().position(|x| &x.spec.name == name)?;
                Some((t, i))
            });
            if let Some((table, i)) = found {
                if table.indexes.get(i).ok_or_else(invalid)?.owner != Owner::None {
                    return Err(SqlError::new("2BP01", format!(
                        "cannot drop index {} because constraint {} on table {} requires it", name, name, table.name)));
                }
                let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
                let oid = table.indexes.remove(i).oid;
                table.comments.remove(&(oid,0));
                tx.drop_relation(oid)?;
                table.save(tx)?;
                self.counters.forget_index(oid);
                for (key,n) in parts {
                    let mut t = self.tables.get(&key).ok_or_else(invalid)?.clone();
                    let Some(i) = t.indexes.iter().position(|x| x.spec.name == n) else { continue; };
                    let oid = t.indexes.remove(i).oid;
                    t.comments.remove(&(oid,0));
                    self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.drop_relation(oid)?;
                    self.counters.forget_index(oid);
                    self.keep_table(t)?;
                }
            } else if s.if_exists {
                result = result.with_notice("NOTICE", SqlError::new("00000", format!("index \"{}\" does not exist, skipping", name)));
            } else {
                return Err(SqlError::new("42704", format!("index \"{}\" does not exist", name)));
            }
        }
        Ok(result)
    }
}

impl Engine {
    pub(super) fn rebuild(&mut self,t:&mut Table,n:usize) -> Result<(),SqlError> {
        let mut x = t.indexes.get(n).ok_or_else(invalid)?.clone();
        // Rebuilding an invalid index checks it as the unique index it was to be.
        if x.extra.invalid { x.extra.invalid = false; x.spec.unique = true; }
        let entries = self.maintaining(t.oid,|db| x.entries(t,db,&db.visibility(t,&[])))?;
        let rows: Vec<_> = entries.into_iter().map(|(_,tid,key)|(key,tid)).collect();
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let oid = if t.schema==temporary::TEMP { tx.temp.build(x.spec.clone(),&rows)? }
            else { tx.index_heap(t.oid,x.spec.clone(),&rows,|| Ok(()))? };
        tx.drop_relation(x.oid)?;
        self.timing.rebuilt(x.oid,oid);
        if let Some(comment) = t.comments.remove(&(x.oid,0)) { t.comments.insert((oid,0),comment); }
        x.oid = oid;
        *t.indexes.get_mut(n).ok_or_else(invalid)? = x;
        Ok(())
    }

    /// `ALTER INDEX .. RENAME TO`, or with no new name `REINDEX INDEX`.
    pub(super) fn alter_index(&mut self,name:&QualifiedName,rename:Option<&sql::Ident>) -> Result<QueryResult,SqlError> {
        self.known_schema(name)?;
        let schema = self.resolve_schema(name);
        let (mut t,n) = self.tables.values().filter(|t|t.schema==schema).find_map(|t|
            t.indexes.iter().position(|x|x.spec.name==name.name).map(|n|(t.clone(),n)))
            .ok_or_else(||SqlError::new("42P01",format!("relation \"{}\" does not exist",name.name)))?;
        self.require_owner(t.oid,"index",&name.name)?;
        let tag = if let Some(id) = rename {
            if self.relation_exists(schema,&id.name) { return Err(SqlError::new("42P07",format!("relation \"{}\" already exists",id.name))); }
            let x = t.indexes.get_mut(n).ok_or_else(invalid)?;
            x.spec.name = id.name.clone();
            if x.owner==Owner::Primary { t.key_name = Some(id.name.clone()); }
            self.relink(t.oid,&name.name,&id.name)?;
            "ALTER INDEX"
        } else {
            self.rebuild(&mut t,n)?;
            for (child,index) in self.attached(&t,&name.name) {
                let name = QualifiedName { name:index,schema:Some(self.space_name(child.schema).to_string()),position:0 };
                self.alter_index(&name,None)?;
            }
            "REINDEX"
        };
        t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(t.key(),t);
        Ok(QueryResult::command(tag.to_string()))
    }
}

/// The positions of the columns that a key constraint names in `INCLUDE`.
fn key_positions(table: &Table, ids: &[sql::Ident]) -> Result<Vec<usize>,SqlError> {
    ids.iter().map(|id| table.column_index(&id.name).ok_or_else(|| SqlError::at("42703",
        format!("column \"{}\" named in key does not exist",id.name),id.position))).collect()
}
