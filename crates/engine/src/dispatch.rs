//! One statement at a time: atomic execution, and which module runs which statement.

use super::*;

impl Engine {
    /// A mark covers heap, registry and catalog edits together. After rollback
    /// the next statement sees the restored table and index definitions.
    pub fn execute(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        self.runtime.take_notices();
        self.stmt_start = micros()?;
        self.patterns = std::sync::Mutex::new(regex::Cache::new(32));
        self.zone_memo = std::sync::Mutex::new(None);
        self.memory.clear();
        let standalone = self.batch.get_mut().is_none();
        self.begin_batch()?;
        // A successful rollback invalidates the statement-start mark.
        if let Statement::RollbackTo(name) = statement {
            let result = self.savepoint(name, "ROLLBACK TO SAVEPOINT");
            if standalone && !self.explicit { self.end_batch(false)?; }
            return result;
        }
        let mark = self.tx()?.mark();
        let announced = exclusion::mark(self);
        let opened = self.temporary.cursors.mark();
        let signalled = self.temporary.signals.mark();
        let descriptors = self.temporary.large.mark();
        let queued = self.timing.queue_mark();
        // A reader's write denial reruns the statement, fetches and all.
        let positions = if self.tx()?.read_view() { self.temporary.cursors.save() } else { None };
        let offsets = if self.tx()?.read_view() { self.temporary.large.offsets() } else { Vec::new() };
        if matches!(statement, Statement::Commit | Statement::Rollback) {
            let commit = matches!(statement, Statement::Commit);
            let explicit = self.explicit;
            self.end_batch(commit)?;
            if !standalone { self.begin_batch()?; }
            let result = QueryResult::command(String::from(if commit { "COMMIT" } else { "ROLLBACK" }));
            if explicit { return Ok(result); }
            return Ok(result.with_notice("WARNING",
                SqlError::new(codes::NO_ACTIVE_SQL_TRANSACTION, "there is no transaction in progress".to_string())));
        }
        let writes = !matches!(explained::acting(statement), Statement::Select(_) | Statement::LockTable(..) | Statement::Setting { .. } | Statement::Explain(_) | Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite
            | Statement::Fetch { .. } | Statement::CloseCursor(_) | Statement::Checkpoint
            | Statement::Listen(_) | Statement::Unlisten(_) | Statement::Notify(..)
            | Statement::Discard(sql::Discard::Plans | sql::Discard::Sequences));
        self.dirty |= writes;
        let mut result = self.run(statement).and_then(|result| {
            self.check_cancel()?;
            Ok(result)
        });
        // A procedural handler may have caught a denied reader write. The
        // statement's outcome is void either way; the session reruns it.
        if self.snapshot_denied() {
            result = Err(SqlError::new("25006", "cannot execute a write in a snapshot reader".to_string()));
        }
        self.absorb();
        self.memory.clear();
        if self.runtime.changed() {
            self.dirty = true;
            if result.is_ok() {
                if let Err(e) = self.reload_transaction() { result = Err(e); }
            }
            if result.is_err() { self.stale = true; }
        }
        if let Ok(q) = &mut result { q.notices.extend(self.runtime.take_notices()); }
        if result.is_ok() { self.settings.settle(); } else { self.settings.discard_live(); }
        if result.is_err() {
            // A private definition may be half made in memory too.
            self.stale |= writes && (!self.tx()?.read_view() || self.tx()?.defining());
            if let Err(e) = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.rollback_to(mark) {
                self.end_batch(false)?;
                return Err(e);
            }
            exclusion::rewind(self,announced);
            self.timing.rewind_queue(queued);
            self.temporary.cursors.rewind(opened);
            self.temporary.signals.rewind(signalled);
            self.temporary.large.rewind(descriptors);
            if self.snapshot_denied() {
                self.temporary.signals.revert(signalled);
                self.temporary.large.restore_offsets(&offsets);
            }
            if let Some(saved) = positions.filter(|_| self.snapshot_denied()) { self.temporary.cursors.restore(saved); }
        }
        if standalone && !self.explicit {
            self.end_batch(result.is_ok())?;
            if let Some(e) = self.take_failed_build() { return Err(e); }
        }
        result
    }

    /// The error that a concurrent index build still owes its client. The
    /// caller commits first: the invalid index outlives the error.
    pub fn take_failed_build(&mut self) -> Option<SqlError> { self.failed_build.take() }

    /// What `ALTER ... IF EXISTS` answers when its relation isn't there.
    fn absent(&self, statement: &Statement) -> Option<QueryResult> {
        let (name,tag) = match statement {
            Statement::Alter(n,sql::Alter::RenameIndex(_) | sql::Alter::AttachIndex(_)) => (n,"ALTER INDEX"),
            Statement::Alter(n,_) | Statement::Owner(n,false,_) => (n,"ALTER TABLE"),
            Statement::AlterView(n,_,false) | Statement::ViewOwner(n,false,_) => (n,"ALTER VIEW"),
            Statement::AlterView(n,_,true) | Statement::ViewOwner(n,true,_) => (n,"ALTER MATERIALIZED VIEW"),
            _ => return None,
        };
        if self.relation_exists(self.resolve_schema(name),&name.name) { return None; }
        Some(QueryResult::command(tag.to_string()).with_notice("NOTICE",
            SqlError::new("00000",format!("relation \"{}\" does not exist, skipping",name.name))))
    }

    /// A failed statement has no QueryResult. Drain diagnostics before
    /// releasing the writer so they cannot reach the next client.
    pub fn error_notices(&self) -> Vec<Notice> { self.runtime.take_notices() }

    pub(crate) fn run(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        // What a nested statement held is given back; a caller that keeps its
        // rows counts them again.
        let _memory = memory::scope(&self.memory);
        if let Statement::Existing(inner) = statement {
            return match self.absent(inner) {
                Some(result) => { self.fire_start(inner)?; Ok(result) }
                None => self.run(inner),
            };
        }
        self.keep_private(statement)?;
        if matches!(statement, Statement::ViewOwner(..) | Statement::Owner(..) | Statement::TypeDdl(..) | Statement::DropType(..) | Statement::View(_) | Statement::Refresh(..) | Statement::AlterView(..) | Statement::DropView(..) | Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateSchema(..) | Statement::DropSchema(..) | Statement::RenameSchema(..) | Statement::Comment(..) | Statement::Routine(_) | Statement::CreateTable(_) | Statement::DropTable(_)
            | Statement::Alter(..) | Statement::Sequence { .. } | Statement::AlterSequence(..) | Statement::DropSequence(_) | Statement::CreateIndex(_) | Statement::DropIndex(..)
            | Statement::Reindex(_) | Statement::Cluster(_) | Statement::Statistics(_)) {
            self.invalidate();
        }
        let standby = self.replication.as_ref().map_or(false, |node| node.standby());
        self.check_write(match explained::acting(statement) {
            Statement::Start(Some(false)) | Statement::BeginReadWrite if standby => return Err(SqlError::new("0A000",
                "cannot set transaction read-write mode during recovery".to_string())),
            Statement::Insert(_) => "INSERT",
            Statement::Update(_) => "UPDATE",
            Statement::Delete(_) => "DELETE",
            // PostgreSQL lets a read-only transaction run a MERGE that writes nothing.
            Statement::Merge(s) if s.clauses.iter().any(|c|c.action != sql::MergeAction::Nothing) => "MERGE",
            Statement::ViewOwner(..) => "ALTER VIEW",
            Statement::Owner(_,schema,_) => if *schema { "ALTER SCHEMA" } else { "ALTER TABLE" },
            Statement::CreateSchema(..) => "CREATE SCHEMA",
            Statement::DropSchema(..) => "DROP SCHEMA",
            Statement::RenameSchema(..) => "ALTER SCHEMA",
            Statement::Comment(..) => "COMMENT",
            Statement::TypeDdl(..) => "CREATE TYPE",
            Statement::DropType(..) => "DROP TYPE",
            Statement::View(v) => if v.materialized { "CREATE MATERIALIZED VIEW" } else { "CREATE VIEW" },
            Statement::Refresh(..) => "REFRESH MATERIALIZED VIEW",
            Statement::AlterView(_,_,materialized) => if *materialized { "ALTER MATERIALIZED VIEW" } else { "ALTER VIEW" },
            Statement::DropView(..) => "DROP VIEW",
            Statement::Temporary(..) | Statement::TableAs(..) | Statement::CreateTable(_) => "CREATE TABLE",
            Statement::DropTable(_) => "DROP TABLE",
            Statement::CreateIndex(_) => "CREATE INDEX",
            Statement::DropIndex(..) => "DROP INDEX",
            Statement::Reindex(_) => "REINDEX",
            Statement::Cluster(_) => "CLUSTER",
            Statement::Statistics(s) => match **s {
                sql::StatisticsStmt::Create { .. } => "CREATE STATISTICS",
                sql::StatisticsStmt::Alter { .. } => "ALTER STATISTICS",
                sql::StatisticsStmt::Drop { .. } => "DROP STATISTICS",
            },
            Statement::Alter(..) => "ALTER TABLE",
            Statement::AlterSequence(..) => "ALTER SEQUENCE",
            Statement::Sequence { alter, .. } => if *alter { "ALTER SEQUENCE" } else { "CREATE SEQUENCE" },
            Statement::DropSequence(_) => "DROP SEQUENCE",
            Statement::Truncate(..) => "TRUNCATE TABLE",
            Statement::Maintenance { vacuum, .. } if standby => if *vacuum { "VACUUM" } else { "ANALYZE" },
            Statement::Extension { create, alter, .. } => if *alter { "ALTER EXTENSION" } else if *create { "CREATE EXTENSION" } else { "DROP EXTENSION" },
            _ => "",
        })?;
        if matches!(statement, Statement::Select(_) | Statement::Explain(_) | Statement::Insert(_)
            | Statement::Update(_) | Statement::Delete(_) | Statement::Merge(_) | Statement::With(..) | Statement::Copy(_) | Statement::Call(_) | Statement::Routine(_)
            | Statement::DeclareCursor(_) | Statement::Fetch { .. }) {
            self.settings.note_query();
        }
        if !self.objects.events.is_empty() { return self.run_watched(statement); }
        self.run_statement(statement)
    }

    /// The statement itself, after the checks that every statement gets.
    pub(super) fn run_statement(&mut self, statement: &Statement) -> Result<QueryResult, SqlError> {
        // A change of definitions may move or drop what has a comment.
        let settles = !self.objects.comments.is_empty() && matches!(statement, Statement::TypeDdl(..) | Statement::DropType(..)
            | Statement::DropView(..) | Statement::DropSchema(..) | Statement::DropTable(_) | Statement::Alter(..) | Statement::DropSequence(_)
            | Statement::DropIndex(..) | Statement::Extension { .. } | Statement::Routine(_));
        let anchors = if settles { self.comment_anchors() } else { Vec::new() };
        let standby = self.replication.as_ref().map_or(false, |node| node.standby());
        let result = match statement {
            Statement::Setting { command, name, value } => self.setting(command, name, value.as_deref()),
            Statement::Routine(src) => self.utility(src),
            Statement::Call(expr) => self.call(expr),
            Statement::LockTable(names,mode,nowait) => {
                if !self.explicit { return Err(SqlError::new("25P01","LOCK TABLE can only be used in transaction blocks".to_string())); }
                for (n,only) in names {
                    self.known_schema(n)?;
                    let t = self.lookup(n)?;
                    self.table_right(t,if *mode == 0 { "select" } else { "update" },&[])?;
                    for t in self.below(t,*only) { self.tx()?.relation(t.oid,*mode,u8::from(*nowait),&t.name)?; }
                }
                Ok(QueryResult::command("LOCK TABLE".to_string()))
            }
            Statement::ViewOwner(n,materialized,role) => {
                let t=self.ddl_table(n)?;
                let kind=if *materialized { "materialized view" } else { "view" };
                if t.kind()!=kind { return Err(SqlError::new("42809",format!("\"{}\" is not a {}",n.name,kind))); }
                self.require_owner(t.oid,kind,&n.name)?;
                self.change_owner(t.oid,"table",&n.name,role,t.schema)?;
                Ok(QueryResult::command(format!("ALTER {}",kind.to_ascii_uppercase())))
            }
            Statement::Owner(n,schema,role) => {
                if *schema {
                    let oid = self.required_schema(&n.name)?;
                    namespace::allow(oid)?;
                    self.change_owner(oid,"schema",&n.name,role,0)?;
                } else if let Some(seq) = self.objects.sequences.get(&namespace::key(self.resolve_schema(n),&n.name)) {
                    self.change_owner(seq.id,"sequence",&n.name,role,seq.schema)?;
                } else {
                    let t = self.ddl_table(n)?;
                    self.change_owner(t.oid,"table",&n.name,role,t.schema)?;
                }
                Ok(QueryResult::command(if *schema { "ALTER SCHEMA" } else { "ALTER TABLE" }.to_string()))
            }
            Statement::CreateSchema(n,skip,role,elements) => self.create_schema(n,*skip,role.as_deref(),elements),
            Statement::DropSchema(names,skip,cascade) => self.drop_schema(names,*skip,*cascade),
            Statement::Statistics(s) => self.statistics_statement(s),
            Statement::RenameSchema(old,new) => self.rename_schema(old,new),
            Statement::Comment(src) => self.utility(src),
            Statement::Select(s) => self.select(s),
            Statement::Insert(s) => self.insert(s),
            Statement::Update(s) => self.update_current(s),
            Statement::Delete(s) => self.delete_current(s),
            Statement::Merge(s) => self.merge(s),
            Statement::Alter(name, sql::Alter::Of(of)) => self.alter_of(name, of.as_ref()),
            Statement::Alter(name, action) => { self.typed_guard(name, action)?; self.alter(name, action) }
            Statement::With(ctes,body) => self.with_changes(ctes,body),
            Statement::SetConstraints(ids,mode) => self.set_constraints(ids,*mode),
            Statement::Savepoint(name) => self.savepoint(name,"SAVEPOINT"),
            Statement::Release(name) => self.savepoint(name,"RELEASE SAVEPOINT"),
            Statement::RollbackTo(name) => self.savepoint(name,"ROLLBACK TO SAVEPOINT"),
            Statement::Sequence { name, alter, missing_ok, options } => self.sequence(name,*alter,*missing_ok,options),
            Statement::AlterSequence(name,change,missing) => self.alter_sequence(name,change,*missing),
            Statement::DropSequence(s) => self.drop_sequence(s),
            Statement::Truncate(names, restart, cascade, only) => self.truncate(names,*restart,*cascade,only),
            Statement::Maintenance { vacuum, spec, .. } => self.maintenance(*vacuum, spec),
            Statement::Extension { alter: true, names, schema, version, .. } =>
                self.alter_extension(names.first().map_or("", |n| n.as_str()), schema.as_deref(), version.as_deref()),
            Statement::Extension { create, names, skip, schema, cascade, .. } => self.extension(*create, names, *skip, schema.as_deref(), *cascade),
            Statement::Discard(what) => self.discard(*what),
            Statement::Listen(_) | Statement::Unlisten(_) | Statement::Notify(..) => self.listen_command(statement),
            Statement::DeclareCursor(d) => self.declare_cursor(d),
            Statement::Fetch { name, direction, is_move } => self.temporary.cursors.fetch(name, *direction, *is_move),
            Statement::CloseCursor(name) => self.close_cursor(name.as_deref()),
            Statement::Prepare(..) | Statement::Execute(..) | Statement::Deallocate(_) | Statement::Copy(_) =>
                Err(SqlError::new("0A000", String::from("statement needs a session"))),
            Statement::Explain(e) => self.explain(e),
            Statement::CreateIndex(s) => self.create_index_statement(s),
            Statement::DropIndex(s, concurrently) => self.drop_index_statement(s, *concurrently),
            Statement::Reindex(s) => self.reindex(s),
            Statement::Cluster(s) => self.cluster(s),
            Statement::TypeDdl(n,a,src) => self.type_ddl(n,a,src),
            Statement::DropType(d,domain) => self.drop_type(d,*domain),
            Statement::View(v) if v.materialized => self.with_access_method(&v.name,&v.parameters,None,|db| db.create_view(v)),
            Statement::View(v) => self.create_view(v),
            Statement::Refresh(n,c,data) => self.refresh_view(n,*c,*data),
            Statement::DropView(d,m) => self.drop_relations(d,if *m { "materialized view" } else { "view" }),
            Statement::AlterView(n,a,materialized) => self.alter_view(n,a,*materialized),
            Statement::Temporary(t,a) => self.with_access_method(&t.name,&t.parameters,None,
                |db| db.create_from(t,Some(*a),&[],None,false)),
            Statement::TableAs(t,a,cols,q,data) => self.with_access_method(&t.name,&t.parameters,None,
                |db| db.create_from(t,*a,cols,Some(q),*data)),
            Statement::CreateTable(s) => self.with_access_method(&s.name,&s.parameters,
                s.parent.as_ref().map(|p| &p.0),|db| db.create_table(s)),
            Statement::DropTable(s) => self.drop_table(s),
            Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite => {
                let result = QueryResult::command(if matches!(statement, Statement::Start(_)) { "START TRANSACTION" } else { "BEGIN" }.to_string());
                if self.explicit {
                    return Ok(result.with_notice("WARNING",
                        SqlError::new("25001", "there is already a transaction in progress".to_string())));
                }
                if !matches!(statement, Statement::Begin | Statement::Start(None)) {
                    let mode = if matches!(statement, Statement::BeginReadOnly | Statement::Start(Some(true))) { "on" } else { "off" };
                    self.settings.run("set", "transaction_read_only", Some(mode))?;
                }
                self.explicit = true;
                Ok(result)
            }
            Statement::Commit | Statement::Rollback | Statement::Chain(_) | Statement::TwoPhase(..) | Statement::Existing(_) => Err(no_transaction()),
            Statement::Checkpoint => self.checkpoint(),
        }?;
        if settles { self.settle_comments(anchors)?; }
        Ok(result)
    }
}

impl Engine {
    /// `CHECKPOINT`: what the store does by itself as the log grows. It is
    /// fuzzy, so writers go on while it flushes.
    fn checkpoint(&mut self) -> Result<QueryResult,SqlError> {
        if !self.sec().has(self.uid(),roles::CHECKPOINT,"usage") {
            return Err(roles::denied("permission denied to execute CHECKPOINT command".to_string())
                .with_detail("Only roles with privileges of the \"pg_checkpoint\" role may execute this command.".to_string()));
        }
        if let Some(store) = &self.store { store.checkpoint()?; }
        Ok(QueryResult::command("CHECKPOINT".to_string()))
    }
}
