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

pub(super) fn missing(name: &str) -> SqlError {
    SqlError::new("3F000",format!("schema \"{}\" does not exist",name))
}

fn check_name(name: &str) -> Result<(),SqlError> {
    if name.starts_with("pg_") {
        return Err(SqlError::new("42939",format!("unacceptable schema name \"{}\"",name))
            .with_detail("The prefix \"pg_\" is reserved for system schemas.".to_string()));
    }
    Ok(())
}

/// The statement with its object in `schema`, where CREATE SCHEMA must put it.
fn placed(element: &Statement,schema: &str) -> Result<Statement,SqlError> {
    let mut element = element.clone();
    let mut inner = &mut element;
    if let Statement::Existing(s) = inner { inner = &mut **s; }
    let written = match inner {
        Statement::CreateTable(t) => &mut t.name.schema,
        Statement::Sequence { name,.. } => &mut name.schema,
        Statement::View(v) => &mut v.name.schema,
        Statement::CreateIndex(x) => &mut x.table.schema,
        Statement::Routine(src) => {
            // GRANT isn't one of these.
            if let Ok(plpgsql::Utility::Trigger(t)) = plpgsql::parse_utility(src) {
                same(functions_user::qualified(&t.table).schema.as_deref(),schema)?;
            }
            return Ok(element);
        }
        _ => return Ok(element),
    };
    same(written.as_deref(),schema)?;
    *written = Some(schema.to_string());
    Ok(element)
}

fn same(written: Option<&str>,schema: &str) -> Result<(),SqlError> {
    match written {
        Some(other) if other != schema => Err(SqlError::new("42P15",
            format!("CREATE specifies a schema ({}) different from the one being created ({})",other,schema))),
        _ => Ok(()),
    }
}

impl Engine {
    pub(super) fn space_id(&self,name: &str) -> Option<u32> {
        if name == "pg_temp" && self.spaces.contains_key(&temporary::TEMP) { return Some(temporary::TEMP); }
        self.spaces.iter().find_map(|(id,s)| if s.name == name { Some(*id) } else { None })
    }

    pub(super) fn required_schema(&self,name: &str) -> Result<u32,SqlError> {
        self.space_id(name).ok_or_else(|| missing(name))
    }

    /// Whether the schema that `n` names is missing. Utility statements say so,
    /// where queries only miss the relation.
    pub(super) fn known_schema(&self,n: &QualifiedName) -> Result<(),SqlError> {
        match &n.schema { Some(s) => self.required_schema(s).map(|_| ()),None => Ok(()) }
    }

    /// `DROP ... IF EXISTS` of `n`: that its schema is missing.
    pub(super) fn schema_skipped(&self,n: &QualifiedName) -> Option<SqlError> {
        self.known_schema(n).err().map(|e| SqlError::new("00000",format!("{}, skipping",e.message)))
    }

    pub(super) fn space_name(&self,id: u32) -> &str {
        self.spaces.get(&id).map_or("",|s| s.name.as_str())
    }

    /// The search path of the text being bound, if it isn't the session's.
    pub(super) fn path_now(&self) -> sql::SearchPath { self.path.try_borrow().ok().and_then(|p| p.clone()) }

    /// Set the search path of the text to be bound next; gives the one before.
    pub(super) fn set_path(&self,path: sql::SearchPath) -> sql::SearchPath {
        match self.path.try_borrow_mut() { Ok(mut now) => std::mem::replace(&mut *now,path),Err(_) => None }
    }

    /// Bind something that was written under the search path `path`.
    pub(super) fn under_path<T>(&self,path: &sql::SearchPath,bind: impl FnOnce() -> T) -> T {
        let around = self.set_path(path.clone());
        let done = bind();
        self.set_path(around);
        done
    }

    /// The schemas where unqualified names in the text being bound are looked
    /// up. A stored path had its rights checked when it was stored.
    pub(super) fn path_ids(&self,implicit: bool) -> Vec<u32> {
        match self.path_now() {
            Some(path) => path.iter().copied().filter(|id| self.spaces.contains_key(id)).collect(),
            None => self.session_path(implicit),
        }
    }

    /// Missing entries (including pg_temp before its creation) are invisible.
    pub(super) fn session_path(&self,implicit: bool) -> Vec<u32> {
        let mut path = Vec::new();
        for text in self.settings.path_names() {
            let name = if text == "$user" { &self.settings.user } else { &text };
            if let Some(id) = self.space_id(name) {
                if self.allowed(self.uid(),id,"schema","usage","",false) && !path.contains(&id) { path.push(id); }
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
        if self.path_now().is_none() && !self.spaces.contains_key(&temporary::TEMP) && self.settings.search_path() == crate::settings::SEARCH_PATH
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
        if n.schema.is_none() && self.transitions.contains(&n.name) {
            return Err(SqlError::new("0A000",format!("relation \"{}\" cannot be the target of a modifying statement",n.name)));
        }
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

    pub(super) fn create_schema(&mut self,name: &str,skip: bool,owner: Option<&str>,elements: &[Statement]) -> Result<QueryResult,SqlError> {
        // CREATE SCHEMA AUTHORIZATION names the schema after the role.
        let named = match owner { Some(s) if name.is_empty() => self.sec().name(self.role_id(s)?).to_string(),_ => name.to_string() };
        let name = named.as_str();
        let result = QueryResult::command("CREATE SCHEMA".to_string());
        self.require(self.sec().database,"database",&self.settings.database,"create")?;
        let creator=match owner { Some(s)=>self.role_id(s)?,None=>self.uid() };
        let role=self.sec().name(creator);
        if !self.sec().has(self.uid(),creator,"set") { return Err(roles::denied(format!("must be able to SET ROLE \"{}\"",role))); }
        check_name(name)?;
        if self.space_id(name).is_some() {
            if skip { return Ok(result.with_notice("NOTICE",SqlError::new("42P06",
                format!("schema \"{}\" already exists, skipping",name)))); }
            return Err(SqlError::new("42P06",format!("schema \"{}\" already exists",name)));
        }
        let space = Namespace { name: name.to_string(), owner: role.to_string(), comment: String::new() };
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.create_relation()?;
        self.put_schema(oid,space)?;
        self.initial_acl(oid,"schema",0,creator)?;
        if elements.is_empty() { return Ok(result); }
        let saved = self.settings.clone();
        let made = self.schema_elements(name,creator,elements);
        self.settings = saved;
        let mut result = result;
        result.notices = made?;
        Ok(result)
    }

    /// What CREATE SCHEMA makes in the new schema belongs to the schema's owner,
    /// who makes it with the schema in front of the `search_path`.
    fn schema_elements(&mut self,schema: &str,owner: u32,elements: &[Statement]) -> Result<Vec<Notice>,SqlError> {
        if owner != self.uid() {
            let [login,session,_] = self.settings.identities;
            self.settings.identities = [login,session,owner];
            self.settings.user = self.sec().name(owner).to_string();
            self.settings.is_superuser = self.sec().admin(owner);
            self.settings.restricted = true;
            self.settings.maintaining = false;
        }
        let path = format!("\"{}\", {}",schema.replace('"',"\"\""),self.settings.search_path());
        self.settings.run("set","search_path",Some(&path))?;
        let mut notices = Vec::new();
        for element in elements {
            let element = placed(element,schema)?;
            self.keep_private(&element)?;
            self.invalidate();
            // Event triggers see one CREATE SCHEMA with all it made.
            notices.extend(self.run_statement(&element)?.notices);
        }
        Ok(notices)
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
            let mut members: Vec<_> = self.tables.values().filter(|t| t.schema == id).cloned().collect();
            members.sort_by(|a,b| a.oid.cmp(&b.oid));
            let functions: Vec<_> = self.objects.functions.iter().filter(|(_,f)| f.schema == id)
                .map(|(&oid,_)| oid).collect();
            // An extension's row types go when it does.
            let types: Vec<_> = self.objects.types.iter().filter(|(oid,t)| t.schema == id && !crate::extensions::member(**oid))
                .map(|(&oid,_)| oid).collect();
            let extensions = self.extensions_in(id);
            let sequences:Vec<_> = self.objects.sequences.values().filter(|s| s.schema==id).cloned().collect();
            // Each member, with what else it brings the dependents of.
            let mut labels: Vec<(u32,String,Vec<u32>)> = members.iter().map(|t| {
                let owned = self.owned_sequences(&t.key(),None).iter().map(|s| s.id).collect();
                (t.oid,format!("{} {}",t.kind(),self.reg_name(2205,t.oid)),owned)
            }).collect();
            for s in sequences.iter().filter(|s| s.owner.is_none()) {
                labels.push((s.id,format!("sequence {}",self.reg_name(2205,s.id)),vec![s.id]));
            }
            for &oid in &functions { labels.push((oid,self.routine_label(oid),vec![oid])); }
            let operators: Vec<u32> = self.objects.operators.iter().filter(|(_,o)| o.schema == id)
                .map(|(&oid,_)| oid).collect();
            for &oid in &operators { labels.push((oid,self.operator_label(oid),Vec::new())); }
            let collations: Vec<u32> = self.objects.collations.iter().filter(|(_,c)| c.schema == id)
                .map(|(&oid,_)| oid).collect();
            for &oid in &collations { labels.push((oid,format!("collation {}",self.collation_label(oid)),Vec::new())); }
            let configurations: Vec<u32> = self.objects.configurations.iter().filter(|(_,c)| c.schema == id)
                .map(|(&oid,_)| oid).collect();
            for &oid in &configurations {
                labels.push((oid,format!("text search configuration {}",self.configuration_label(oid)),Vec::new()));
            }
            for &oid in &types {
                let ids = match self.objects.types.get(&oid).map(|t| &t.kind) {
                    Some(named::Data::Multirange(_)) => continue,
                    Some(named::Data::Range(_)) => vec![oid,crate::ranges_user::multi_oid(oid)],
                    _ => vec![oid],
                };
                labels.push((oid,format!("type {}",self.reg_name(2206,oid)),ids));
            }
            // Statistics on a table elsewhere; the others go with their tables.
            let extended: Vec<(String,u32,String)> = self.objects.extended.iter()
                .filter(|(_,s)| s.schema == id && !members.iter().any(|t| t.oid == s.table))
                .map(|(k,s)| (k.clone(),s.oid,format!("statistics object {}",self.statistics_label(s)))).collect();
            for (_,oid,label) in &extended { labels.push((*oid,label.clone(),Vec::new())); }
            for (extension,record) in &extensions { labels.push((*record,format!("extension {}",extension),Vec::new())); }
            labels.sort_by(|a,b| a.0.cmp(&b.0));
            // Typed tables of other schemas go with their types.
            let typed: Vec<(u32,u32)> = self.tables_of_types(&types).into_iter()
                .filter(|(table,_)| !members.iter().any(|m| m.oid == *table)).collect();
            if !labels.is_empty() {
                let gone = sequence::Gone { objects: labels.iter().map(|l| l.0).collect(),column: None };
                let on = format!("schema {}",system::quote(name));
                let mut found = views::Cascade::default();
                // A partition goes with its table.
                let under: Vec<u32> = members.iter().filter(|t| t.part.parent.as_ref().map_or(false,|p| gone.objects.contains(&p.0))).map(|t| t.oid).collect();
                for (oid,label,ids) in labels {
                    if !under.contains(&oid) { found.add(label,&on); }
                    for f in self.dependents_of(&ids,&gone)? { found.add(f.label,&f.on); }
                }
                for &oid in &configurations {
                    for d in self.configuration_dependents(oid) {
                        if let Some((object,on)) = d.line.split_once(" depends on ") { found.add(object.to_string(),on); }
                    }
                }
                self.report_typed(&typed,&mut found);
                // What uses an extension of this schema goes with it.
                for (extension,_) in &extensions {
                    for d in self.extension_dependents(extension) {
                        if let Some((object,on)) = d.line.split_once(" depends on ") { found.add(object.to_string(),on); }
                    }
                }
                for t in &members {
                    for c in self.heirs(t).into_iter().filter(|c| c.schema != id) {
                        found.add(format!("table {}",self.reg_name(2205,c.oid)),&format!("table {}",self.reg_name(2205,t.oid)));
                    }
                }
                let root = format!("schema {}",name);
                found.finish(cascade,if names.len() == 1 { Some(root.as_str()) } else { None },&mut result)?;
                if !extensions.is_empty() {
                    let dropped: Vec<String> = extensions.iter().map(|e| e.0.clone()).collect();
                    self.extension(false,&dropped,false,None,true)?;
                }
                let ids: Vec<u32> = sequences.iter().map(|s| s.id).chain(functions.iter().chain(&types).copied()).collect();
                let dependents = self.dependents_of(&ids,&gone)?;
                self.remove_dependents(dependents)?;
            }
            if !members.is_empty() {
                for t in members {
                    if !self.tables.contains_key(&t.key()) { continue; }
                    let n = QualifiedName { name: t.name.clone(),schema: Some(name.clone()),position: 0 };
                    self.drop_relations(&DropTable { names: vec![n],if_exists: false,cascade: true },t.kind())?;
                }
            }
            self.drop_tables_of_types(&typed)?;
            for s in sequences.iter().filter(|s| s.owner.is_none()) { s.remove(self)?; }
            for oid in operators { self.delete_operator(oid)?; }
            for oid in collations { self.delete_collation(oid)?; }
            for oid in configurations { self.discard_configuration(oid)?; }
            for oid in functions { self.delete_function(oid)?; }
            for oid in types { self.delete_type(oid)?; }
            for (key,..) in extended { self.delete_statistics(&key)?; }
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
        crate::inherit_ddl::gather(&mut result);
        Ok(result)
    }
}
