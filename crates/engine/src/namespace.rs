//! Names are looked up against the session path at bind and execute time.
//! The dictionary uses the namespace OID, so schema rename is one catalog edit.
use super::*;

#[derive(Clone)]
pub(super) struct Namespace {
    pub name: String,
    pub owner: String,
    pub comment: String,
}
pub(super) type Spaces = BTreeMap<u32,Namespace>;

pub(super) fn builtins() -> Spaces {
    let mut spaces = BTreeMap::new();
    for (id,name) in [(11,"pg_catalog"),(99,"pg_toast"),(2200,"public"),(13317,"information_schema")] {
        let owner = if id == 2200 { "pg_database_owner" } else { "rattledb" };
        let comment = if id == 2200 { "standard public schema" } else { "" };
        spaces.insert(id,Namespace { name: name.to_string(),owner: owner.to_string(),comment: comment.to_string() });
    }
    spaces
}

pub(super) fn key(id: u32, name: &str) -> String {
    if id == 2200 { name.to_string() } else { format!("{}\0{}",id,name) }
}

pub(super) fn display_name(n: &QualifiedName) -> String {
    match &n.schema { Some(s) => format!("{}.{}",s,n.name), None => n.name.clone() }
}

pub(super) fn allow(id: u32) -> Result<(),SqlError> {
    if matches!(id,11|99|13317) {
        return Err(SqlError::new("42501","permission denied: system catalog is read-only".to_string()));
    }
    Ok(())
}

fn missing(name: &str) -> SqlError {
    SqlError::new("3F000",format!("schema \"{}\" does not exist",name))
}

fn check_name(name: &str) -> Result<(),SqlError> {
    if name.starts_with("pg_") {
        return Err(SqlError::new("42939",format!("unacceptable schema name \"{}\"",name))
            .with_detail("The prefix \"pg_\" is reserved for system schemas.".to_string()));
    }
    Ok(())
}

impl Engine {
    pub(super) fn space_id(&self,name: &str) -> Option<u32> {
        if name == "pg_temp" && self.spaces.contains_key(&temporary::TEMP) { return Some(temporary::TEMP); }
        self.spaces.iter().find_map(|(id,s)| if s.name == name { Some(*id) } else { None })
    }

    pub(super) fn required_schema(&self,name: &str) -> Result<u32,SqlError> {
        self.space_id(name).ok_or_else(|| missing(name))
    }

    pub(super) fn space_name(&self,id: u32) -> &str {
        self.spaces.get(&id).map_or("",|s| s.name.as_str())
    }

    /// Missing entries (including pg_temp before its creation) are invisible.
    pub(super) fn path_ids(&self,implicit: bool) -> Vec<u32> {
        let mut path = Vec::new();
        if let Some(raw) = self.settings.values.get("search_path") {
            if let Ok(tokens) = sql::lexer::tokenize(raw) {
                for token in tokens {
                    if let sql::lexer::TokenKind::Word { text,.. } = token.kind {
                        let name = if text == "$user" { &self.settings.user } else { &text };
                        if let Some(id) = self.space_id(name) {
                            if self.allowed(self.uid(),id,"schema","usage","",false) && !path.contains(&id) { path.push(id); }
                        }
                    }
                }
            }
        }
        if implicit && !path.contains(&11) { path.insert(0,11); }
        if implicit && self.spaces.contains_key(&temporary::TEMP) && !path.contains(&temporary::TEMP) { path.insert(0,temporary::TEMP); }
        path
    }

    pub(super) fn resolve_schema(&self,n: &QualifiedName) -> u32 {
        if let Some(s) = &n.schema { return self.space_id(s).unwrap_or(0); }
        // The default path is on every bind and every heap lookup. Avoid
        // allocating lexer tokens when no role schema shadows public.
        if !self.spaces.contains_key(&temporary::TEMP) && self.settings.values.get("search_path").map(|s| s.as_str()) == Some("\"$user\", public")
            && self.space_id(&self.settings.user).is_none() && self.space_name(2200) == "public" {
            if self.virtuals.contains_key(&key(11,&n.name)) { return 11; }
            if self.tables.contains_key(&n.name) && self.allowed(self.uid(),2200,"schema","usage","",false) { return 2200; }
        }
        self.path_ids(true).into_iter().find(|id| self.relation_exists(*id,&n.name)).unwrap_or(0)
    }

    pub(super) fn creation_schema(&self,n: &QualifiedName) -> Result<u32,SqlError> {
        let id = match &n.schema {
            Some(s) => self.required_schema(s).map_err(|e| e.or_at(n.position))?,
            None => self.path_ids(false).first().copied().ok_or_else(|| SqlError::at("3F000",
                "no schema has been selected to create in".to_string(),n.position))?,
        };
        allow(id)?;
        self.require(id,"schema",self.space_name(id),"create").map_err(|e|e.or_at(n.position))?;
        Ok(id)
    }

    pub(super) fn writable(&self,n: &QualifiedName) -> Result<&Table,SqlError> {
        let table = self.lookup(n)?;
        if table.oid < 16384 {
            let kind = if system::layout(table.oid).map(|p| p.0) == Some("v") { "view" } else { "table" };
            return Err(SqlError::new("42501",format!("permission denied for {} {}",kind,table.name)));
        }
        Ok(table)
    }

    pub(super) fn put_schema(&mut self,oid: u32,space: Namespace) -> Result<(),SqlError> {
        space.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?,oid)?;
        self.spaces.insert(oid,space);
        Ok(())
    }

    pub(super) fn create_schema(&mut self,name: &str,skip: bool,owner: Option<&str>) -> Result<QueryResult,SqlError> {
        let result = QueryResult::command("CREATE SCHEMA".to_string());
        check_name(name)?;
        if self.space_id(name).is_some() {
            if skip { return Ok(result.with_notice("NOTICE",SqlError::new("42P06",
                format!("schema \"{}\" already exists, skipping",name)))); }
            return Err(SqlError::new("42P06",format!("schema \"{}\" already exists",name)));
        }
        self.require(self.sec().database,"database",&self.settings.database,"create")?;
        let creator=match owner { Some(s)=>self.role_id(s)?,None=>self.uid() };
        let role=self.sec().name(creator);
        if !self.sec().has(self.uid(),creator,"set") { return Err(roles::denied(format!("must be able to SET ROLE \"{}\"",role))); }
        let space = Namespace { name: name.to_string(), owner: role.to_string(), comment: String::new() };
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.create_relation()?;
        self.put_schema(oid,space)?;
        self.initial_acl(oid,"schema",0,creator)?;
        Ok(result)
    }

    pub(super) fn rename_schema(&mut self,old: &str,new: &str) -> Result<QueryResult,SqlError> {
        let id = self.required_schema(old)?;
        allow(id)?;
        self.require_owner(id,"schema",old)?;
        self.require(self.sec().database,"database",&self.settings.database,"create")?;
        check_name(new)?;
        if self.space_id(new).is_some() {
            return Err(SqlError::new("42P06",format!("schema \"{}\" already exists",new)));
        }
        let mut space = self.spaces.get(&id).cloned().ok_or_else(no_transaction)?;
        space.name = new.to_string();
        self.put_schema(id,space)?;
        Ok(QueryResult::command("ALTER SCHEMA".to_string()))
    }

    pub(super) fn drop_schema(&mut self,names: &[String],skip: bool,cascade: bool) -> Result<QueryResult,SqlError> {
        let mut result = QueryResult::command("DROP SCHEMA".to_string());
        for name in names {
            let id = match self.space_id(name) {
                Some(id) => id,
                None if skip => {
                    result = result.with_notice("NOTICE",SqlError::new("00000",
                        format!("schema \"{}\" does not exist, skipping",name)));
                    continue;
                }
                None => return Err(missing(name)),
            };
            allow(id)?;
            self.require_owner(id,"schema",name)?;
            if id == temporary::TEMP { return Err(SqlError::new("0A000","cannot drop temporary schema".to_string())); }
            if self.objects.types.values().any(|t| t.schema == id) {
                return Err(SqlError::new("2BP01",format!("cannot drop schema {} because other objects depend on it",name)));
            }
            let mut members: Vec<_> = self.tables.values().filter(|t| t.schema == id).cloned().collect();
            members.sort_by(|a,b| a.oid.cmp(&b.oid));
            let functions: Vec<_> = self.objects.functions.iter().filter(|(_,f)| f.schema == id)
                .map(|(&oid,_)| oid).collect();
            let sequences:Vec<_> = self.objects.sequences.values().filter(|s| s.schema==id).cloned().collect();
            // Each member, with the sequences whose dependents it brings along.
            let mut labels: Vec<(u32,String,Vec<u32>)> = members.iter().map(|t| {
                let owned = self.owned_sequences(&t.key(),None).iter().map(|s| s.id).collect();
                (t.oid,format!("{} {}",t.kind(),self.reg_name(2205,t.oid)),owned)
            }).collect();
            for s in sequences.iter().filter(|s| s.owner.is_none()) {
                labels.push((s.id,format!("sequence {}",self.reg_name(2205,s.id)),vec![s.id]));
            }
            for &oid in &functions { labels.push((oid,self.routine_label(oid),Vec::new())); }
            labels.sort_by(|a,b| a.0.cmp(&b.0));
            if !labels.is_empty() {
                let gone = sequence::Gone { objects: labels.iter().map(|l| l.0).collect(),column: None };
                let on = format!("schema {}",system::quote(name));
                let mut found = views::Cascade::default();
                for (_,label,ids) in labels {
                    found.add(label,&on);
                    for f in self.sequence_dependents(&ids,&gone)? { found.add(f.label,&f.on); }
                }
                found.finish(cascade,Some(&format!("schema {}",name)),&mut result)?;
                let ids: Vec<u32> = sequences.iter().map(|s| s.id).collect();
                let dependents = self.sequence_dependents(&ids,&sequence::Gone::default())?;
                self.remove_dependents(dependents)?;
                for s in sequences.iter().filter(|s| s.owner.is_none()) { s.remove(self)?; }
                for oid in functions {
                    if self.objects.functions.contains_key(&oid) { self.delete_function(oid)?; }
                }
            }
            if !members.is_empty() {
                for t in members {
                    if !self.tables.contains_key(&t.key()) { continue; }
                    let n = QualifiedName { name: t.name.clone(),schema: Some(name.clone()),position: 0 };
                    self.drop_relations(&DropTable { names: vec![n],if_exists: false,cascade: true },t.kind())?;
                }
            }
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            if id == 2200 {
                // A tombstone distinguishes DROP public from a pre-v4 directory.
                Namespace { name: String::new(),owner: String::new(),comment: String::new() }.save(tx,id)?;
            } else {
                tx.catalog_delete(id)?;
                tx.drop_relation(id)?;
            }
            self.remove_acl(id)?;
            self.spaces.remove(&id);
        }
        Ok(result)
    }

    pub(super) fn comment(&mut self,kind: &str,n: &QualifiedName,col: Option<&str>,value: Option<&str>) -> Result<QueryResult,SqlError> {
        let value = value.unwrap_or("");
        if kind == "schema" {
            let id = self.required_schema(&n.name)?;
            allow(id)?;
            let mut space = self.spaces.get(&id).cloned().ok_or_else(no_transaction)?;
            self.require_owner(id,"schema",&n.name)?;
            space.comment = value.to_string();
            self.put_schema(id,space)?;
        } else {
            let schema = self.resolve_schema(n);
            allow(schema)?;
            let (mut table,oid,num) = match kind {
                "index" => self.tables.values().filter(|t| t.schema == schema).find_map(|t|
                    t.indexes.iter().find(|x| x.spec.name == n.name).map(|x| (t.clone(),x.oid,0)))
                    .ok_or_else(|| SqlError::new("42P01",format!("relation \"{}\" does not exist",display_name(n))))?,
                "table"|"column" => {
                    let t = self.ddl_table(n)?;
                    let num = match col {
                        Some(c) => t.column_index(c).ok_or_else(|| SqlError::new("42703",
                            format!("column \"{}\" of relation \"{}\" does not exist",c,t.name)))?.saturating_add(1),
                        None => 0,
                    };
                    (t.clone(),t.oid,num)
                }
                _ => return Err(SqlError::new("0A000",format!("COMMENT ON {} is not supported yet",kind))),
            };
            self.require_owner(table.oid,"table",&table.name)?;
            if value.is_empty() { table.comments.remove(&(oid,num)); }
            else { table.comments.insert((oid,num),value.to_string()); }
            table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
            self.tables.insert(table.key(),table);
        }
        Ok(QueryResult::command("COMMENT".to_string()))
    }
}
