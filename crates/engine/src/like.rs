//! `CREATE TABLE (LIKE source ...)`.

use std::collections::BTreeMap;
use sql::Like;
use super::*;
use crate::index::{Extra, Owner, EXPR};

/// Where a column of a new table comes from.
pub(super) enum Slot<'a> {
    Written(&'a sql::ColumnDef),
    /// A copy, with the options of its identity sequence.
    Copied(ColumnDef,Option<sql::SequenceOptions>),
    /// Inherited and also written.
    Merged(ColumnDef,&'a sql::ColumnDef),
}

impl Slot<'_> {
    pub fn name(&self) -> &str {
        match self { Slot::Written(c) => &c.name.name, Slot::Copied(c,_) | Slot::Merged(c,_) => &c.name }
    }
}

/// A table that is copied, and where its columns start in the new one.
pub(super) struct Origin {
    table: Table,
    like: Like,
    start: usize,
}

impl Engine {
    /// The columns of a new table in order, and the tables copied into it.
    pub(super) fn slots<'a>(&self, s: &'a CreateTable) -> Result<(Vec<Slot<'a>>,Vec<Origin>),SqlError> {
        let mut slots = Vec::new();
        let mut origins = Vec::new();
        let mut likes = s.like.iter().peekable();
        for n in 0..=s.columns.len() {
            while let Some(like) = likes.next_if(|l| l.at <= n) {
                let table = self.like_source(&like.source)?;
                let start = slots.len();
                for c in &table.columns { slots.push(self.like_column(&table,c,like)); }
                origins.push(Origin { table, like: like.clone(), start });
            }
            if let Some(c) = s.columns.get(n) { slots.push(Slot::Written(c)); }
        }
        Ok((slots,origins))
    }

    fn like_source(&self, name: &QualifiedName) -> Result<Table,SqlError> {
        self.known_schema(name).map_err(|e| e.or_at(name.position))?;
        let schema = self.resolve_schema(name);
        let refuse = |what: &str| Err(SqlError::at("42809",format!("relation \"{}\" is invalid in LIKE clause",name.name),name.position)
            .with_detail(format!("This operation is not supported for {}.",what)));
        if self.objects.sequences.contains_key(&namespace::key(schema,&name.name)) { return refuse("sequences"); }
        if self.tables.values().any(|t| t.schema == schema && t.indexes.iter().any(|x| x.spec.name == name.name)) { return refuse("indexes"); }
        let t = match self.lookup(name) {
            Ok(t) => t.clone(),
            Err(e) => return self.composite_source(name).ok_or(e),
        };
        self.table_right(&t,"select",&[])?;
        Ok(t)
    }

    /// The fields of a composite type, as a table of that shape.
    fn composite_source(&self, name: &QualifiedName) -> Option<Table> {
        let (oid,found) = self.named(&namespace::display_name(name))?;
        let schema = found.schema;
        let named::Data::Composite(fields) = &found.kind else { return None; };
        let columns = fields.iter().enumerate().map(|(n,(name,ty))| ColumnDef { name:name.clone(),ty:*ty,
            dimensions:u16::from(ty.element().is_some()),generated:None,identity:None,small:false,domain:found.domains.get(n).copied().unwrap_or(0),max_length:found.modifiers.get(n).copied().flatten(),
            not_null:false,default:None,collation:0,physical:Default::default() }).collect();
        Some(Table { unlogged:false,generated:Vec::new(),view:None,schema,owner:String::new(),comments:BTreeMap::new(),rules:Vec::new(),
            key_name:None,name:name.name.clone(),oid,columns,primary_key:Vec::new(),indexes:Vec::new(),part:Default::default(),settings:Default::default() })
    }

    fn like_column<'a>(&self, from: &Table, c: &ColumnDef, like: &Like) -> Slot<'a> {
        let mut copy = c.clone();
        let mut sequence = None;
        if c.identity.is_some() {
            copy.default = None;
            copy.identity = None;
            if like.has(Like::IDENTITY) {
                if let Some(s) = self.owned_sequences(&from.key(),Some(&c.name)).first() {
                    copy.identity = c.identity;
                    sequence = Some(sql::SequenceOptions { start:Some(s.start),increment:Some(s.step),min:Some(Some(s.min)),
                        max:Some(Some(s.max)),cycle:Some(s.cycle),cache:Some(s.cache),..Default::default() });
                }
            }
        }
        if !like.has(Like::DEFAULTS) { copy.default = None; }
        if !like.has(Like::GENERATED) { copy.generated = None; }
        copy.physical.options.clear();
        if !like.has(Like::STORAGE) { copy.physical.storage = 0; }
        if !like.has(Like::COMPRESSION) { copy.physical.compression = 0; }
        Slot::Copied(copy,sequence)
    }

    /// Let the copied expressions name the new table instead of the old one.
    pub(super) fn like_names(&self, t: &mut Table, origins: &[Origin]) {
        for o in origins { t.rename_stored(&o.table.name,&t.name.clone(),true); }
    }

    /// Copy the checks, indexes and comments that `LIKE` asks for.
    pub(super) fn like_rest(&mut self, t: &mut Table, origins: &[Origin]) -> Result<(),SqlError> {
        for o in origins {
            let from = &o.table;
            if o.like.has(Like::COMMENTS) {
                for n in 0..from.columns.len() {
                    let (old,new) = (n.saturating_add(1),n.saturating_add(o.start).saturating_add(1));
                    if let Some(text) = from.comments.get(&(from.oid,old)) { t.comments.insert((t.oid,new),text.clone()); }
                }
            }
            if o.like.has(Like::CONSTRAINTS) {
                for r in &from.rules { if matches!(r.test,constraints::Test::Check(_)) { self.like_check(t,o,r)?; } }
            }
            if o.like.has(Like::INDEXES) {
                for x in &from.indexes { self.like_index(t,o,x)?; }
            }
        }
        Ok(())
    }

    fn like_check(&mut self, t: &mut Table, o: &Origin, rule: &constraints::Rule) -> Result<(),SqlError> {
        if t.rules.iter().any(|r| r.name == rule.name) || t.indexes.iter().any(|x| x.owner != Owner::None && x.spec.name == rule.name) {
            return Err(SqlError::new("42710",format!("constraint \"{}\" for relation \"{}\" already exists",rule.name,t.name)));
        }
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
        t.rules.push(constraints::Rule { oid,..rule.clone() });
        t.rules.sort_by(|a,b| a.name.cmp(&b.name));
        self.like_names(t,std::slice::from_ref(o));
        if o.like.has(Like::COMMENTS) {
            let key = comments::hash(&rule.name);
            if let Some(text) = self.objects.comments.get(&(comments::CONSTRAINT,o.table.oid,key)).map(|c| c.1.clone()) {
                self.set_comment((comments::CONSTRAINT,t.oid,key),&text)?;
            }
        }
        Ok(())
    }

    fn like_index(&mut self, t: &mut Table, o: &Origin, x: &index::Index) -> Result<(),SqlError> {
        let moved = |slot: usize| if slot == EXPR { EXPR } else { slot.saturating_add(o.start) };
        let order: Vec<_> = x.keys.iter().enumerate().map(|(n,&slot)| {
            let c = if x.extra.access.is_some() { None } else { x.spec.columns.get(n) };
            (moved(slot),c.map_or(false,|c| c.desc),c.map_or(false,|c| c.nulls_first))
        }).collect();
        let mut extra = Extra { expressions:BTreeMap::new(),predicate:None,include:x.extra.include.iter().map(|&i| moved(i)).collect(),
            clustered:false,replica:false,invalid:false,parent:None,..x.extra.clone() };
        for (&n,(e,_)) in &x.extra.expressions {
            let mut e = e.clone();
            alter::rename_columns(vec![&mut e],&o.table.name,&t.name,true);
            extra.expressions.insert(n,self.settled(t,&e,"index expression")?);
        }
        if let Some((e,_)) = &x.extra.predicate {
            let mut e = e.clone();
            alter::rename_columns(vec![&mut e],&o.table.name,&t.name,true);
            extra.predicate = Some(self.settled(t,&e,"index predicate")?);
        }
        if x.owner == Owner::Primary {
            if !t.primary_key.is_empty() {
                return Err(SqlError::new(codes::INVALID_TABLE_DEFINITION,format!("multiple primary keys for table \"{}\" are not allowed",t.name)));
            }
            t.primary_key = order.iter().map(|k| k.0).collect();
            for &(slot,_,_) in &order { t.columns.get_mut(slot).ok_or_else(no_transaction)?.not_null = true; }
        }
        self.build(t,None,order,x.spec.unique || x.owner != Owner::None,x.owner,extra)?;
        if o.like.has(Like::COMMENTS) {
            if let (Some(text),Some(new)) = (o.table.comments.get(&(x.oid,0)),t.indexes.last().map(|x| x.oid)) {
                t.comments.insert((new,0),text.clone());
            }
        }
        Ok(())
    }
}
