//! Who owns a large object, who may use it, and what the catalogs say of it.
use super::*;
use crate::large_objects::{put_meta, Meta, Source};
use crate::lo_functions::missing;
use crate::grants::{Acl, Grant};
use plpgsql::Cursor;
use types::Value;

type Res<T> = Result<T,SqlError>;

/// The class of `pg_largeobject` in `pg_description`.
pub(super) const CLASS: u32 = 2613;
const KIND: &str = "large object";

/// The stored form of an explicit ACL: version, count, then each grant.
fn encode(a: &Acl) -> Res<Vec<u8>> {
    let mut v = vec![1];
    let count = u16::try_from(a.items.len()).map_err(|_| SqlError::new("54000","too many privileges".to_string()))?;
    v.extend_from_slice(&count.to_le_bytes());
    for g in &a.items {
        v.extend_from_slice(&g.by.to_le_bytes());
        v.extend_from_slice(&g.to.to_le_bytes());
        v.push(if g.right == "select" { 0 } else { 1 });
        v.push(u8::from(g.option));
    }
    Ok(v)
}

fn decode(oid: u32, owner: u32, bytes: &[u8]) -> Res<Acl> {
    let bad = crate::large_objects::corrupt;
    let count = bytes.get(1..3).and_then(|b| <[u8; 2]>::try_from(b).ok()).map(u16::from_le_bytes).ok_or_else(bad)?;
    let items = bytes.get(3..).ok_or_else(bad)?;
    if bytes.first() != Some(&1) || items.len() != usize::from(count) * 10 { return Err(bad()); }
    let mut a = Acl::new(oid,owner,KIND);
    a.explicit = true;
    a.items.clear();
    for item in items.chunks(10) {
        let word = |at: usize| item.get(at..at + 4).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(u32::from_le_bytes).ok_or_else(bad);
        let right = if item.get(8) == Some(&0) { "select" } else { "update" };
        a.items.push(Grant { by: word(0)?, to: word(4)?, right: right.to_string(), column: String::new(),
            option: item.get(9) == Some(&1) });
    }
    Ok(a)
}

fn acl_of(m: &Meta) -> Res<Acl> {
    match &m.acl {
        Some(bytes) => decode(m.oid,m.owner,bytes),
        None => Ok(Acl::new(m.oid,m.owner,KIND)),
    }
}

impl Engine {
    fn compat_privileges(&self) -> Res<bool> {
        Ok(self.settings.current("lo_compat_privileges")?.is_some_and(|v| v == "on"))
    }

    fn large_member(&self, role: u32) -> bool { self.superuser() || self.sec().has(self.uid(),role,"usage") }

    pub(super) fn large_require(&self, m: &Meta, right: &str) -> Res<()> {
        if self.compat_privileges()? || self.superuser() { return Ok(()); }
        let a = acl_of(m)?;
        let who = self.uid();
        if a.items.iter().any(|g| g.right == right && (g.to == 0 || self.sec().has(who,g.to,"usage"))) { return Ok(()); }
        Err(crate::roles::denied(format!("permission denied for large object {}",m.oid)))
    }

    pub(super) fn large_require_owner(&self, m: &Meta) -> Res<()> {
        if self.compat_privileges()? || self.large_member(m.owner) { return Ok(()); }
        Err(crate::roles::denied(format!("must be owner of large object {}",m.oid)))
    }

    /// Every large object of the database.
    fn large_all(&self) -> Res<Vec<Meta>> {
        let Some(l) = self.large_layout()? else { return Ok(Vec::new()); };
        crate::large_objects::all(Source::Live(&*self.tx()?),l)
    }

    /// Writes a changed metadata row.
    fn large_save(&self, m: &Meta) -> Res<()> {
        let (l,_) = self.large_lookup(m.oid)?;
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        put_meta(slot.as_mut().ok_or_else(no_transaction)?,l,m,false)
    }

    pub(super) fn large_acl(&self, oid: u32) -> Res<Acl> {
        acl_of(&self.large_lookup(oid)?.1)
    }

    pub(super) fn put_large_acl(&self, a: &Acl) -> Res<()> {
        let (_,mut m) = self.large_lookup(a.object)?;
        m.acl = Some(encode(a)?);
        self.large_save(&m)
    }

    fn large_transfer(&self, mut m: Meta, new: u32) -> Res<()> {
        if m.acl.is_some() {
            let mut a = acl_of(&m)?;
            // What the new owner already held merges with what it takes over.
            let mut items: Vec<Grant> = Vec::new();
            for mut g in std::mem::take(&mut a.items) {
                if g.to == m.owner { g.to = new; }
                if g.by == m.owner { g.by = new; }
                match items.iter_mut().find(|h| h.by == g.by && h.to == g.to && h.right == g.right) {
                    Some(held) => held.option |= g.option,
                    None => items.push(g),
                }
            }
            a.items = items;
            m.acl = Some(encode(&a)?);
        }
        m.owner = new;
        self.large_save(&m)
    }

    /// `ALTER LARGE OBJECT oid OWNER TO role`, from after `large`.
    pub(super) fn alter_large_object(&mut self, c: &mut Cursor) -> Res<QueryResult> {
        c.need("object")?;
        let oid = c.large_object_id()?;
        c.need("owner")?;
        c.need("to")?;
        let role = c.id()?;
        let (_,m) = self.large_lookup(oid)?;
        if !self.large_member(m.owner) {
            return Err(crate::roles::denied(format!("must be owner of large object {}",oid)));
        }
        let new = self.role_id(&role)?;
        if new != m.owner {
            if !self.sec().has(self.uid(),new,"set") {
                return Err(crate::roles::denied(format!("must be able to SET ROLE \"{}\"",role)));
            }
            self.large_transfer(m,new)?;
        }
        Ok(QueryResult::command("ALTER LARGE OBJECT".to_string()))
    }

    pub(super) fn comment_large_object(&mut self, oid: u32, comment: Option<String>) -> Res<()> {
        let (_,mut m) = self.large_lookup(oid)?;
        if !self.large_member(m.owner) {
            return Err(crate::roles::denied(format!("must be owner of large object {}",oid)));
        }
        m.comment = comment.filter(|c| !c.is_empty());
        self.large_save(&m)
    }

    pub(super) fn large_comments(&self) -> Res<Vec<(u32,String)>> {
        Ok(self.large_all()?.into_iter().filter_map(|m| Some((m.oid,m.comment?))).collect())
    }

    /// The large objects that keep `DROP ROLE` from dropping `role`.
    pub(super) fn large_dependencies(&self, role: u32) -> Vec<(u32,String)> {
        let mut v = Vec::new();
        for m in self.large_all().unwrap_or_default() {
            if m.owner == role { v.push((m.oid,format!("owner of large object {}",m.oid))); }
            else if acl_of(&m).is_ok_and(|a| a.items.iter().any(|g| g.by == role || g.to == role)) {
                v.push((m.oid,format!("privileges for large object {}",m.oid)));
            }
        }
        v
    }

    /// The part of `DROP OWNED` and `REASSIGN OWNED` (`new` is not 0) for large objects.
    pub(super) fn large_owned(&self, old: u32, new: u32) -> Res<()> {
        for m in self.large_all()? {
            if new != 0 {
                if m.owner == old { self.large_transfer(m,new)?; }
                continue;
            }
            if m.owner == old {
                let (l,_) = self.large_lookup(m.oid)?;
                self.large_remove(l,&m)?;
                continue;
            }
            if m.acl.is_none() { continue; }
            let mut a = acl_of(&m)?;
            let before = a.items.len();
            a.items.retain(|g| g.to != old && g.by != old);
            if before != a.items.len() {
                a.prune(self.sec(),true)?;
                self.put_large_acl(&a)?;
            }
        }
        Ok(())
    }

    /// The rows of `pg_largeobject` or of `pg_largeobject_metadata`.
    pub(super) fn large_rows(&self, pages: bool) -> Res<Vec<[(&'static str,Value); 3]>> {
        let Some(l) = self.large_layout()? else { return Ok(Vec::new()); };
        let tx = self.tx()?;
        let source = Source::Live(&tx);
        let mut rows = Vec::new();
        for m in crate::large_objects::all(source,l)? {
            let oid = Value::Int8(i64::from(m.oid));
            if pages {
                for (_,page,data) in crate::large_objects::pages(source,l,m.oid)? {
                    rows.push([("loid",oid.clone()),("pageno",Value::Int4(page)),("data",Value::Bytea(data))]);
                }
            } else {
                let acl = match &m.acl {
                    None => Value::Null,
                    Some(_) => types::arrays::strings(acl_of(&m)?.strings(self.sec(),"").into_iter().map(Some).collect())?,
                };
                rows.push([("oid",oid),("lomowner",Value::Int8(i64::from(m.owner))),("lomacl",acl)]);
            }
        }
        Ok(rows)
    }
}
