//! The syntax tree that the parser produces. Positions are byte offsets into the query text.

/// The statements of two-phase commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwoPhase {
    /// PREPARE TRANSACTION
    Prepare,
    /// COMMIT PREPARED
    Commit,
    /// ROLLBACK PREPARED
    Rollback,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    /// Two-phase commit, with the global transaction identifier.
    TwoPhase(TwoPhase, String),
    /// Routine and trigger utilities keep their source for the durable catalog.
    Routine(String),
    TypeDdl(QualifiedName,TypeAction,String),
    DropType(DropTable,bool),
    View(View),
    Refresh(QualifiedName, bool, bool),
    DropView(DropTable, bool),
    /// The flag says `MATERIALIZED`.
    AlterView(QualifiedName, Alter, bool),
    /// `ALTER SEQUENCE` where it changes what a sequence is called or who
    /// has it rather than how it counts. The flag is `IF EXISTS`.
    AlterSequence(QualifiedName, SequenceChange, bool),
    /// `ALTER ... IF EXISTS`: the statement to run if its relation is there.
    Existing(Box<Statement>),
    ViewOwner(QualifiedName, bool, String),
    Temporary(CreateTable, OnCommit),
    TableAs(CreateTable, Option<OnCommit>, Vec<Ident>, Box<Select>, bool),
    Call(Expr),
    /// The tables, each with whether it was written with `ONLY`; mode; `NOWAIT`.
    LockTable(Vec<(QualifiedName,bool)>,u8,bool),
    Owner(QualifiedName, bool, String),
    /// The name, or nothing for that of the owner; `IF NOT EXISTS`; the owner;
    /// what to make in it, in the order in which it is made.
    CreateSchema(String, bool, Option<String>, Vec<Statement>),
    DropSchema(Vec<String>, bool, bool),
    RenameSchema(String, String),
    /// `COMMENT ON`, as written.
    Comment(String),
    Select(Select),
    With(Vec<Cte>,Box<Statement>),
    Insert(Insert),
    Update(Update),
    Delete(Delete),
    Merge(Merge),
    Explain(Box<Explain>),
    Statistics(Box<StatisticsStmt>),
    CreateIndex(CreateIndex),
    SetConstraints(Vec<QualifiedName>, bool),
    /// The flag is `CONCURRENTLY`.
    DropIndex(DropTable, bool),
    Reindex(Reindex),
    Cluster(Cluster),
    CreateTable(CreateTable),
    DropTable(DropTable),
    Alter(QualifiedName, Alter),
    /// The tables, RESTART IDENTITY, CASCADE, and which tables have ONLY.
    Truncate(Vec<QualifiedName>, bool, bool, Vec<bool>),
    Savepoint(String),
    Release(String),
    RollbackTo(String),
    Sequence { name: QualifiedName, alter: bool, missing_ok: bool, options: SequenceOptions },
    DropSequence(DropTable),
    /// `CREATE EXTENSION` (`create`) or `DROP EXTENSION`; schema is the SCHEMA clause.
    Extension { create: bool, names: Vec<String>, skip: bool, schema: Option<String>, cascade: bool,
        /// ALTER EXTENSION: with `schema`, SET SCHEMA; without it, UPDATE, to `version` if given.
        alter: bool, version: Option<String> },
    Maintenance { vacuum: bool, table: Option<QualifiedName>, spec: Box<Maintain> },
    Prepare(String, Vec<TypeName>, Box<Statement>),
    Execute(String, Vec<Expr>),
    Deallocate(Option<String>),
    /// `LISTEN channel`.
    Listen(String),
    /// `UNLISTEN channel`, or `UNLISTEN *` (`None`).
    Unlisten(Option<String>),
    /// `NOTIFY channel [, 'payload']`.
    Notify(String, String),
    /// `DISCARD`: forget part of the session's state.
    Discard(Discard),
    /// SQL `DECLARE name ... CURSOR ... FOR query`.
    DeclareCursor(Box<DeclareCursor>),
    /// `FETCH`, or `MOVE` when `is_move`.
    Fetch { name: String, direction: FetchDirection, is_move: bool },
    /// `CLOSE name`, or `CLOSE ALL` for `None`.
    CloseCursor(Option<String>),
    Copy(CopyStatement),
    Setting { command: String, name: String, value: Option<String> },
    Start(Option<bool>),
    Begin,
    BeginReadWrite,
    BeginReadOnly,
    Commit,
    Rollback,
    /// `COMMIT AND CHAIN` (true) or `ROLLBACK AND CHAIN`.
    Chain(bool),
    Checkpoint,
}

/// `EXPLAIN` with its options as they work together.
#[derive(Debug, Clone, PartialEq)]
pub struct Explain {
    /// Run the statement and show what it did.
    pub analyze: bool,
    pub timing: bool,
    pub summary: bool,
    /// Plan without values for the parameters.
    pub generic: bool,
    pub format: PlanFormat,
    /// A query, a change of rows, `Execute`, `DeclareCursor`, `TableAs` or a
    /// materialized `View`.
    pub statement: Statement,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlanFormat { Text, Json, Xml, Yaml }

/// The parts of a `DECLARE CURSOR` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclareCursor {
    pub name: String,
    pub binary: bool,
    /// `SCROLL` (true), `NO SCROLL` (false), or left to the query's plan.
    pub scroll: Option<bool>,
    pub insensitive: bool,
    pub hold: bool,
    /// A `SELECT`, or a `With` whose data-modifying CTEs the engine rejects.
    pub query: Box<Statement>,
    /// The text of the whole query string, as `pg_cursors.statement` shows it.
    pub source: String,
}

/// Where `FETCH` and `MOVE` go, also in PL/pgSQL. `None` counts are `ALL`;
/// a negative count turns `Forward` into `Backward` and back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FetchDirection {
    Forward(Option<i64>),
    Backward(Option<i64>),
    Absolute(i64),
    Relative(i64),
}

/// What `DISCARD` forgets. `TEMPORARY` is read as `Temp`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Discard { All, Plans, Sequences, Temp }

/// One `name [value]` entry of a VACUUM or ANALYZE option list, as written.
#[derive(Debug, Clone, PartialEq)]
pub struct MaintOption {
    pub name: String,
    pub value: Option<String>,
    pub position: usize,
}

/// What a VACUUM or ANALYZE statement asked for. The legacy keywords and the
/// parenthesized list are kept apart so the engine can apply PostgreSQL's
/// option rules and error texts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Maintain {
    pub full: bool,
    pub freeze: bool,
    pub verbose: bool,
    pub analyze: bool,
    pub options: Vec<MaintOption>,
    pub targets: Vec<(QualifiedName, Vec<Ident>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SequenceChange {
    /// A change that `ALTER TABLE` can also make.
    Alter(Alter),
    Owner(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Alter {
    /// `ALTER COLUMN c SET STATISTICS n`; -1 restores the default target.
    Statistics(Ident, i64),
    /// `SET (...)`: storage parameters.
    Set(Vec<(String,String)>),
    /// `RESET (...)`.
    Reset(Vec<String>),
    /// `ALTER COLUMN c SET (...)`.
    ColumnSet(Ident, Vec<(String,String)>),
    ColumnReset(Ident, Vec<String>),
    Storage(Ident, String),
    Compression(Ident, String),
    Replica(ReplicaIdentity),
    SetSchema(String),
    Multiple(Vec<Alter>),
    AddMissing(ColumnDef),
    DropExisting(Ident,bool),
    ColumnType(Ident, TypeName, Option<Expr>, Option<Ident>),
    RenameConstraint(Ident,Ident),
    RenameIndex(Ident),
    /// `ADD CONSTRAINT .. {PRIMARY KEY|UNIQUE} USING INDEX i`.
    UsingIndex { name: Option<String>, index: Ident, primary: bool, mode: Option<bool>, position: usize },
    /// `SET UNLOGGED` (true) or `SET LOGGED`.
    Persistence(bool),
    /// `CLUSTER ON i`, or `SET WITHOUT CLUSTER` as `None`.
    Cluster(Option<Ident>),
    PrimaryKey { name: Option<String>, columns: Vec<Ident>, include: Vec<Ident>, mode: Option<bool>, position: usize },
    Unique { name: Option<String>, columns: Vec<Ident>, options: KeyOptions },
    /// Whether it may be missing, and whether what depends on it goes too.
    DropConstraint(Ident, bool, bool),
    Constraint(Constraint, bool),
    Validate(Ident),
    Default(Ident, Option<Expr>),
    Identity(Ident, IdentityChange),
    NotNull(Ident, bool),
    Add(ColumnDef),
    Drop(Ident, bool),
    RenameRelation(Ident),
    Rename(Ident, Ident),
    /// The action, written with `ONLY`: partitions are left alone.
    Only(Box<Alter>),
    /// `ATTACH PARTITION p bound`.
    Attach(QualifiedName, PartitionBound),
    /// `DETACH PARTITION p [CONCURRENTLY | FINALIZE]`.
    /// The flag is `CONCURRENTLY`.
    Detach(QualifiedName,bool),
    /// `ALTER INDEX i ATTACH PARTITION p`.
    AttachIndex(QualifiedName),
    /// `INHERIT p`.
    Inherit(QualifiedName),
    /// `NO INHERIT p`.
    NoInherit(QualifiedName),
    /// `OF type`, or `NOT OF` as `None`.
    Of(Option<QualifiedName>),
}

/// `REPLICA IDENTITY`.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplicaIdentity { Default, Full, Nothing, Index(Ident) }

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Strategy { Range, List, Hash }

/// `PARTITION BY strategy (keys)`.
#[derive(Debug, Clone, PartialEq)]
pub struct PartitionBy {
    pub strategy: Strategy,
    /// Each key, and where it starts.
    pub keys: Vec<(Expr,usize)>,
    pub position: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RangeEnd { Min(usize), Max(usize), Value(Expr) }

impl RangeEnd {
    pub fn position(&self) -> usize {
        match self { RangeEnd::Min(at) | RangeEnd::Max(at) => *at, RangeEnd::Value(e) => e.position }
    }
}

/// What `FOR VALUES` or `DEFAULT` says of a partition, and where its first
/// word (`IN`, `FROM`, `WITH` or `DEFAULT`) is.
#[derive(Debug, Clone, PartialEq)]
pub enum PartitionBound {
    Default(usize),
    List(Vec<Expr>, usize),
    Range(Vec<RangeEnd>, Vec<RangeEnd>, usize),
    /// Modulus and remainder.
    Hash(i64, i64, usize),
}

impl PartitionBound {
    pub fn position(&self) -> usize {
        match self {
            PartitionBound::Default(at) | PartitionBound::List(_, at) | PartitionBound::Range(_, _, at) | PartitionBound::Hash(_, _, at) => *at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OnCommit { Preserve, Delete, Drop }

#[derive(Debug,Clone,PartialEq)]
pub enum TypeAction {
    Owner(String,bool),
    Enum(Vec<String>),
    Composite(Vec<(String,TypeName)>),
    Range(Box<RangeDef>),
    Domain(TypeName,Vec<DomainAction>),
    AddValue(String,Option<(bool,String)>,bool),
    RenameValue(String,String),
    AlterDomain(DomainAction),
    /// `RENAME TO`, and whether it's said of a domain.
    Rename(String,bool),
    SetSchema(String,bool),
    /// Each attribute action ends with whether it says CASCADE.
    AddAttribute(String,TypeName,bool),
    /// The flags are IF EXISTS and CASCADE.
    DropAttribute(String,bool,bool),
    AlterAttribute(String,TypeName,bool),
    RenameAttribute(String,String,bool),
    /// Several of ADD, DROP and ALTER ATTRIBUTE in one statement, in the order that PostgreSQL
    /// does them.
    Attributes(Vec<TypeAction>),
}

/// The attributes of `CREATE TYPE ... AS RANGE`, as written.
#[derive(Debug,Clone,PartialEq)]
pub struct RangeDef {
    pub subtype: TypeName,
    pub opclass: Option<String>,
    pub collation: Option<String>,
    pub canonical: Option<String>,
    pub diff: Option<String>,
    /// `multirange_type_name`, with its schema if it names one.
    pub multirange: Option<String>,
}

#[derive(Debug,Clone,PartialEq)]
pub enum DomainAction {
    Default(Option<Expr>),
    NotNull(bool),
    Check(Option<String>,Expr),
    Drop(String,bool),
    /// `COLLATE` of `CREATE DOMAIN`.
    Collate(Ident),
}

/// Keep the defining query text for recovery and bind the parsed tree now.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub name: QualifiedName,
    pub replace: bool,
    pub temporary: bool,
    pub materialized: bool,
    /// `WITH (...)`, in written order.
    pub parameters: Vec<(String,String)>,
    pub skip: bool,
    pub populated: bool,
    pub columns: Vec<Ident>,
    pub check: String,
    pub query: Box<Select>,
    pub source: String,
}

/// A name and where it appears.
/// The column name of a whole-row reference `t.*` inside an expression.
pub const WHOLE_ROW: &str = "\0*";

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub position: usize,
}

/// A possibly schema-qualified name, such as `t` or `public.t`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QualifiedName {
    pub schema: Option<String>,
    pub name: String,
    pub position: usize,
}

/// A type as written, with multi-word names joined by one space (`double precision`) and
/// synonyms of the same spelling family normalized (`char varying` → `character varying`).
#[derive(Debug, Clone, PartialEq)]
pub struct TypeName {
    pub dimensions: u16,
    pub name: String,
    pub modifiers: Vec<i64>,
    pub position: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IdentityChange {
    Add(bool, SequenceOptions),
    Set(bool),
    Drop(bool),
    Restart(Option<i64>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SequenceOptions {
    pub temporary: bool,
    pub name: Option<QualifiedName>,
    pub ty: Option<String>,
    pub start: Option<i64>,
    pub restart: Option<Option<i64>>,
    pub increment: Option<i64>,
    pub min: Option<Option<i64>>,
    pub max: Option<Option<i64>>,
    pub cycle: Option<bool>,
    pub cache: Option<i64>,
    pub owner: Option<Option<(QualifiedName, String)>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    NoAction, Restrict, Cascade, SetNull(Vec<Ident>), SetDefault(Vec<Ident>),
}

/// `LIKE source [INCLUDING ...]` among a table's columns.
#[derive(Debug, Clone, PartialEq)]
pub struct Like {
    /// How many columns are written before it.
    pub at: usize,
    pub source: QualifiedName,
    /// The `Like` constants of what to copy besides the columns.
    pub options: u16,
}

impl Like {
    pub const COMMENTS: u16 = 1;
    pub const COMPRESSION: u16 = 2;
    pub const CONSTRAINTS: u16 = 4;
    pub const DEFAULTS: u16 = 8;
    pub const GENERATED: u16 = 16;
    pub const IDENTITY: u16 = 32;
    pub const INDEXES: u16 = 64;
    pub const STATISTICS: u16 = 128;
    pub const STORAGE: u16 = 256;
    pub const ALL: u16 = 511;
    pub fn has(&self, what: u16) -> bool { self.options & what != 0 }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Constraint {
    /// The flag is `NO INHERIT`.
    Check(Option<String>, Expr, bool),
    Foreign {
        name: Option<String>, columns: Vec<Ident>, parent: QualifiedName, keys: Vec<Ident>,
        mode: Option<bool>, full: bool, delete: Action, update: Action,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDef {
    pub storage: Option<String>,
    pub compression: Option<String>,
    pub generated: Option<Expr>,
    pub primary_mode: Option<bool>,
    pub options: KeyOptions,
    pub constraints: Vec<Constraint>,
    pub identity: Option<(bool, SequenceOptions)>,
    pub name: Ident,
    pub type_name: TypeName,
    pub not_null: bool,
    pub primary_key: bool,
    pub key_name: Option<String>,
    pub unique: bool,
    pub unique_name: Option<String>,
    pub default: Option<Expr>,
    /// `COLLATE`, the schema if written kept before a NUL.
    pub collation: Option<Ident>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateTable {
    pub unlogged: bool,
    /// Written as `SELECT .. INTO`.
    pub into: bool,
    pub primary_mode: Option<bool>,
    pub constraints: Vec<Constraint>,
    pub name: QualifiedName,
    pub if_not_exists: bool,
    /// `WITH (...)`, in written order.
    pub parameters: Vec<(String,String)>,
    pub like: Vec<Like>,
    pub columns: Vec<ColumnDef>,
    /// A table constraint `PRIMARY KEY (a, b)`.
    pub primary_key: Option<Vec<Ident>>,
    /// `INCLUDE (columns)` of the primary key.
    pub primary_include: Vec<Ident>,
    pub key_name: Option<String>,
    pub unique: Vec<(Option<String>, Vec<Ident>, KeyOptions)>,
    pub partition: Option<Box<PartitionBy>>,
    /// `INHERITS (...)`, in written order.
    pub inherits: Vec<QualifiedName>,
    /// `OF type`: the columns then have no types.
    pub of_type: Option<QualifiedName>,
    /// `PARTITION OF`: the columns then have no types.
    pub parent: Option<Box<(QualifiedName, PartitionBound)>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyOptions {
    /// None means NOT DEFERRABLE. Otherwise store the initial mode.
    pub mode: Option<bool>,
    pub nulls_equal: bool,
    pub exclude: bool,
    /// A non-btree method, operator class or general exclusion. The
    /// engine moves it out before comparing stored options with defaults.
    pub access: Option<Box<Access>>,
    /// `INCLUDE` columns. The engine moves them into the index's own list.
    pub include: Vec<Ident>,
    /// The elements of an exclusion constraint if one is an expression,
    /// else empty. The engine moves them into the index's keys.
    pub elements: Vec<Expr>,
}

/// Index access method clauses beyond plain btree keys.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Access {
    /// Lowercase method name as written after USING.
    pub method: String,
    /// Operator class per key column, if written.
    pub opclasses: Vec<Option<String>>,
    /// The schema each was written with, which only an extension's needs.
    pub class_schemas: Vec<Option<String>>,
    /// The `(name = value, ...)` after each written operator class.
    pub parameters: Vec<Vec<(String, String)>>,
    /// Exclusion operator per key column (empty for CREATE INDEX).
    pub operators: Vec<String>,
    /// Storage parameters in written order, fillfactor included.
    pub options: Vec<(String, String)>,
    /// Exclusion constraint WHERE clause.
    pub predicate: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndex {
    /// `ON ONLY`: not for the partitions.
    pub only: bool,
    pub concurrently: bool,
    pub include: Vec<Ident>,
    pub predicate: Option<Expr>,
    pub nulls_equal: bool,
    pub fillfactor: Option<i64>,
    pub name: Option<String>,
    pub table: QualifiedName,
    pub unique: bool,
    pub if_not_exists: bool,
    /// Column, descending, NULLS FIRST (defaults resolved by parser).
    pub columns: Vec<(Expr, bool, bool)>,
    pub access: Option<Box<Access>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReindexKind { Index, Table, Schema, Database, System }

#[derive(Debug, Clone, PartialEq)]
pub struct Reindex {
    pub kind: ReindexKind,
    /// Only `DATABASE` and `SYSTEM` may leave it out.
    pub name: Option<QualifiedName>,
    pub concurrently: bool,
}

/// `CLUSTER [table [USING index]]`; without a table, every clustered one.
#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub table: Option<QualifiedName>,
    pub index: Option<Ident>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropTable {
    pub names: Vec<QualifiedName>,
    pub if_exists: bool,
    pub cascade: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InsertSource {
    Values(Vec<Vec<Expr>>),
    Select(Box<Select>),
    DefaultValues,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    pub predicate: Option<Expr>,
    pub columns: Vec<Expr>,
    pub constraint: Option<Ident>,
    pub assignments: Vec<Assignment>,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Insert {
    pub alias: Option<String>,
    pub conflict: Option<Conflict>,
    /// True for OVERRIDING SYSTEM VALUE, false for USER.
    pub overriding: Option<bool>,
    pub returning: Vec<SelectItem>,
    pub handed: Vec<Handed>,
    pub table: QualifiedName,
    pub columns: Option<Vec<Ident>>,
    /// For a query as the source: the targets that are only a part of their
    /// column, one place per column, or nothing if there are none.
    pub places: Vec<Option<Expr>>,
    pub source: InsertSource,
    /// As [`TableRef::system_columns`], for the target.
    pub system_columns: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRef {
    pub lateral: bool,
    pub rows_from: Vec<Expr>,
    /// The column definition list of each function inside `ROWS FROM(...)`,
    /// in order. Empty when no function has one.
    pub item_columns: Vec<Vec<(Ident, TypeName)>>,
    pub function: Option<(Expr, bool)>,
    pub derived: Option<Box<Select>>,
    pub name: QualifiedName,
    pub alias: Option<String>,
    pub columns: Vec<Ident>,
    /// The types of a column definition list, `f() AS t(a int, b text)`: empty, or one
    /// for each of `columns`.
    pub column_types: Vec<TypeName>,
    /// Set where the statement's text names a system column: 0 none, 1 one of
    /// `xmin`, `xmax`, `cmin` or `cmax`, 2 `ctid` among them.
    pub system_columns: u8,
    /// The names of the relation's first columns when a stored definition was
    /// written, if they have changed. It doesn't see the columns after them.
    pub known: Vec<String>,
    /// Written with `ONLY`: not its partitions.
    pub only: bool,
    /// `TABLESAMPLE`: only a part of the table's rows.
    pub sample: Option<Box<Sample>>,
    /// A joined table in parentheses. Its tables are seen under their own names.
    pub nested: Option<Box<FromItem>>,
}

/// `TABLESAMPLE method (args) [REPEATABLE (seed)]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub method: QualifiedName,
    pub args: Vec<Expr>,
    pub repeatable: Option<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JoinKind { Inner, Left, Right, Full }

#[derive(Debug, Clone, PartialEq)]
pub enum JoinCondition {
    Cross,
    On(Expr),
    Using(Vec<Ident>),
    Natural,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Join {
    pub kind: JoinKind,
    pub table: TableRef,
    pub condition: JoinCondition,
}

/// Explicit joins bind more tightly than commas.
#[derive(Debug, Clone, PartialEq)]
pub struct FromItem {
    pub first: TableRef,
    pub joins: Vec<Join>,
}

impl FromItem {
    /// The tables that are joined, those of parenthesized joins included.
    pub fn tables(&self) -> Vec<&TableRef> {
        let mut out = Vec::new();
        let mut pending = vec![self];
        while let Some(item) = pending.pop() {
            for r in std::iter::once(&item.first).chain(item.joins.iter().map(|j| &j.table)) {
                match &r.nested { Some(inner) => pending.push(&**inner), None => out.push(r) }
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SelectItem {
    /// `*`
    Wildcard { position: usize },
    /// `t.*`
    TableWildcard { table: String, position: usize },
    Expr { expr: Expr, alias: Option<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrderItem {
    pub expr: Expr,
    pub descending: bool,
    /// `NULLS FIRST` or `NULLS LAST` if given. PostgreSQL's default puts nulls last when
    /// ascending and first when descending.
    pub nulls_first: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SetOp { Union, Intersect, Except }

impl SetOp {
    pub fn name(self) -> &'static str {
        match self {
            SetOp::Union => "UNION",
            SetOp::Intersect => "INTERSECT",
            SetOp::Except => "EXCEPT",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Compound {
    pub op: SetOp,
    pub all: bool,
    pub left: Select,
    pub right: Select,
    /// The rows of a VALUES list from the third on, all of them equals of the
    /// first two; `None` for a written set operation.
    pub rows: Option<Vec<Select>>,
    pub height: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Search {
    pub breadth: bool,
    pub keys: Vec<Ident>,
    pub column: Ident,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cycle {
    pub keys: Vec<Ident>,
    pub mark: Ident,
    pub values: Option<(Expr, Expr)>,
    pub path: Ident,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cte {
    pub change: Option<Box<Statement>>,
    pub recursive: bool,
    pub materialized: Option<bool>,
    pub search: Option<Search>,
    pub cycle: Option<Cycle>,
    pub name: Ident,
    pub columns: Vec<Ident>,
    pub query: Box<Select>,
}

/// Strength increases from KEY SHARE through UPDATE.
#[derive(Debug, Clone, PartialEq)]
pub struct RowLock {
    pub strength: u8,
    pub targets: Vec<Ident>,
    pub nowait: bool,
    pub skip: bool,
}

/// The schemas that unqualified names are looked up in, by OID; `None` stands
/// for the session's own setting.
pub type SearchPath = Option<std::sync::Arc<Vec<u32>>>;

/// The role whose rights and row policies apply to the relations of a query,
/// and how it finds the names in it. The parser never sets one: it is for a
/// query that the engine puts together from parts of different users.
#[derive(Debug, Clone, PartialEq)]
pub struct Principal {
    pub role: u32,
    pub path: SearchPath,
    /// The query was planned as this role before, so its right to read holds.
    pub cleared: bool,
}

/// A RETURNING list that is evaluated over the rows which another one gives:
/// each is a row of `table`, followed by one of `from`. The parser never sets
/// one: it is for a write that a rule carries out by another write.
#[derive(Debug, Clone, PartialEq)]
pub struct Handed {
    pub table: TableRef,
    pub from: Vec<FromItem>,
    pub items: Vec<SelectItem>,
    pub principal: Principal,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Select {
    pub principal: Option<Principal>,
    pub locks: Vec<RowLock>,
    pub with_ties: bool,
    pub ctes: Vec<Cte>,
    pub set: Option<Box<Compound>>,
    /// An empty list means plain DISTINCT, a nonempty one means DISTINCT ON.
    pub distinct: Option<Vec<Expr>>,
    pub items: Vec<SelectItem>,
    pub from: Vec<FromItem>,
    pub filter: Option<Expr>,
    pub group_by: Vec<Expr>,
    /// Each set indexes group_by, before alias resolution.
    pub sets: Vec<Vec<usize>>,
    /// GROUP BY as written, for printing it; empty without grouping sets.
    pub grouping: Vec<Grouping>,
    pub group_distinct: bool,
    pub windows: Vec<(Ident, Window)>,
    pub having: Option<Expr>,
    pub order_by: Vec<OrderItem>,
    /// `None` for no limit; `LIMIT ALL` is also `None`.
    pub limit: Option<Expr>,
    pub offset: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    pub column: Ident,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub from: Vec<FromItem>,
    pub returning: Vec<SelectItem>,
    pub handed: Vec<Handed>,
    pub table: TableRef,
    pub assignments: Vec<Assignment>,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Delete {
    pub from: Vec<FromItem>,
    pub returning: Vec<SelectItem>,
    pub handed: Vec<Handed>,
    pub table: TableRef,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Merge {
    /// The target; a column list is never present.
    pub table: TableRef,
    /// The data source, always exactly one FROM item (a list so that it
    /// walks like `UPDATE ... FROM`).
    pub from: Vec<FromItem>,
    pub on: Expr,
    /// `WHEN` clauses in the order written; the first that applies wins.
    pub clauses: Vec<MergeWhen>,
    pub returning: Vec<SelectItem>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MergeMatch { Matched, NotMatchedByTarget, NotMatchedBySource }

#[derive(Debug, Clone, PartialEq)]
pub struct MergeWhen {
    pub matched: MergeMatch,
    pub condition: Option<Expr>,
    pub action: MergeAction,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MergeAction {
    Update(Vec<Assignment>),
    Delete,
    /// `values` is `None` for `DEFAULT VALUES`.
    Insert { columns: Option<Vec<Ident>>, overriding: Option<bool>, values: Option<Vec<Expr>> },
    Nothing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    /// Where PostgreSQL would point an error about this expression: an operator's symbol, a
    /// function's name, a literal's first character.
    pub position: usize,
    /// The height of the tree under this node, which bounds recursion over it.
    pub height: usize,
}

impl Expr {
    /// The expression under a `COLLATE`, or the expression itself.
    pub fn uncollated(mut self) -> Expr {
        match &mut self.kind {
            ExprKind::Function { name, args, .. } if name == "#collate" && !args.is_empty() => args.swap_remove(0),
            _ => self,
        }
    }

    /// As `uncollated`, by reference.
    pub fn uncollated_ref(&self) -> &Expr {
        match &self.kind {
            ExprKind::Function { name, args, .. } if name == "#collate" => args.first().unwrap_or(self),
            _ => self,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum UnaryOp {
    Not,
    Minus,
    Plus,
    /// An operator that rattleDB doesn't know, kept so the error can name it.
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BinaryOp {
    And,
    Or,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Concat,
    Other(String),
}

impl BinaryOp {
    pub fn symbol(&self) -> &str {
        match self {
            BinaryOp::And => "AND",
            BinaryOp::Or => "OR",
            BinaryOp::Eq => "=",
            BinaryOp::NotEq => "<>",
            BinaryOp::Lt => "<",
            BinaryOp::LtEq => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::GtEq => ">=",
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
            BinaryOp::Pow => "^",
            BinaryOp::Concat => "||",
            BinaryOp::Other(s) => s.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WhenClause {
    pub condition: Expr,
    pub result: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Edge {
    Before(Option<Expr>),
    Current,
    After(Option<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub position: usize,
    pub unit: String,
    pub start: Edge,
    pub end: Edge,
    pub exclude: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Window {
    pub base: Option<Ident>,
    pub direct: bool,
    pub partition: Vec<Expr>,
    pub order: Vec<OrderItem>,
    pub frame: Option<Frame>,
}

/// An item of GROUP BY: keys by their index, or `rollup`, `cube` or `sets`.
#[derive(Debug, Clone, PartialEq)]
pub enum Grouping {
    Keys(Vec<usize>),
    Nested(&'static str, Vec<Grouping>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Options {
    pub order: Vec<OrderItem>,
    pub within: bool,
    pub filter: Option<Expr>,
    pub over: Option<Window>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Modified(Box<Expr>, Box<Options>),
    Param(usize),
    Null,
    Bool(bool),
    /// A numeric literal as written; a leading `-` is folded in, as PostgreSQL does, so that
    /// `-2147483648` is an `integer`.
    Number(String),
    String(String),
    /// `DEFAULT` in `INSERT ... VALUES` or `UPDATE ... SET`.
    Default,
    Column { table: Option<String>, name: String },
    Unary { op: UnaryOp, operand: Box<Expr> },
    Binary { op: BinaryOp, left: Box<Expr>, right: Box<Expr> },
    IsNull { operand: Box<Expr>, negated: bool },
    /// `IS [NOT] TRUE`, `IS [NOT] FALSE`, or `IS [NOT] UNKNOWN` (`value` is `None`).
    IsBool { operand: Box<Expr>, value: Option<bool>, negated: bool },
    IsDistinctFrom { left: Box<Expr>, right: Box<Expr>, negated: bool },
    Between { operand: Box<Expr>, low: Box<Expr>, high: Box<Expr>, negated: bool, symmetric: bool },
    Scalar(Box<Select>),
    ArrayQuery(Box<Select>),
    Exists(Box<Select>),
    Quantified { operand: Box<Expr>, op: BinaryOp, all: bool, query: Box<Select> },
    InList { operand: Box<Expr>, list: Vec<Expr>, negated: bool },
    Like { operand: Box<Expr>, pattern: Box<Expr>, escape: Option<Box<Expr>>, negated: bool, case_insensitive: bool },
    Cast { operand: Box<Expr>, type_name: TypeName },
    /// A function call; `star` is `count(*)`. The name is lower case without
    /// `pg_catalog.`, and `builtin` says that it was written with it.
    Function { name: String, args: Vec<Expr>, star: bool, distinct: bool, builtin: bool },
    Case { operand: Option<Box<Expr>>, whens: Vec<WhenClause>, else_result: Option<Box<Expr>> },
}

impl ExprKind {
    /// The height of the tallest child, or 0 for a leaf.
    pub fn child_height(&self) -> usize {
        fn h(e: &Expr) -> usize {
            e.height
        }
        fn opt(e: &Option<Box<Expr>>) -> usize {
            match e {
                Some(e) => e.height,
                None => 0,
            }
        }
        match self {
            ExprKind::Param(_) | ExprKind::Null | ExprKind::Bool(_) | ExprKind::Number(_) | ExprKind::String(_) | ExprKind::Default => 0,
            ExprKind::Column { .. } | ExprKind::ArrayQuery(_) | ExprKind::Scalar(_) | ExprKind::Exists(_) => 0,
            ExprKind::Quantified { operand, .. } => h(operand),
            ExprKind::Unary { operand, .. } => h(operand),
            ExprKind::Binary { left, right, .. } => h(left).max(h(right)),
            ExprKind::IsNull { operand, .. } | ExprKind::IsBool { operand, .. } => h(operand),
            ExprKind::IsDistinctFrom { left, right, .. } => h(left).max(h(right)),
            ExprKind::Between { operand, low, high, .. } => h(operand).max(h(low)).max(h(high)),
            ExprKind::InList { operand, list, .. } => list.iter().map(h).fold(h(operand), usize::max),
            ExprKind::Like { operand, pattern, escape, .. } => h(operand).max(h(pattern)).max(opt(escape)),
            ExprKind::Cast { operand, .. } => h(operand),
            ExprKind::Modified(call, opts) => {
                let mut n = call.height.max(opts.filter.as_ref().map_or(0, h));
                for k in &opts.order { n = n.max(k.expr.height); }
                if let Some(w) = &opts.over {
                    for k in &w.order { n = n.max(k.expr.height); }
                    for e in &w.partition { n = n.max(e.height); }
                    if let Some(f) = &w.frame {
                        for edge in [&f.start, &f.end] {
                            if let Edge::Before(Some(e)) | Edge::After(Some(e)) = edge { n = n.max(e.height); }
                        }
                    }
                }
                n
            }
            ExprKind::Function { args, .. } => args.iter().map(h).fold(0, usize::max),
            ExprKind::Case { operand, whens, else_result } => whens
                .iter()
                .map(|w| w.condition.height.max(w.result.height))
                .fold(opt(operand).max(opt(else_result)), usize::max),
        }
    }
}

/// COPY retains identifiers for column lookup and diagnostics. An empty list
/// after one of the FORCE options means all columns.
#[derive(Debug, Clone, PartialEq)]
pub struct CopyStatement {
    pub source: CopySource,
    pub input: bool,
    pub binary: bool,
    pub csv: bool,
    pub header: CopyHeader,
    pub delimiter: u8,
    pub quote: u8,
    pub escape: u8,
    pub null: String,
    pub force_quote: Option<Vec<Ident>>,
    pub force_null: Option<Vec<Ident>>,
    pub force_not_null: Option<Vec<Ident>>,
    /// What stands for a column's default in the data.
    pub default: Option<String>,
    /// The name of the data's encoding, and where the option is.
    pub encoding: Option<(String, usize)>,
    /// ON_ERROR ignore: skip a row with a value that its type refuses.
    pub ignore: bool,
    pub verbose: bool,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CopyHeader {
    No,
    Yes,
    /// The names in it must be those of the columns.
    Match,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CopySource {
    Table(QualifiedName, Option<Vec<Ident>>),
    Query(Box<Select>),
}

/// The statements on extended statistics objects.
#[derive(Debug, Clone, PartialEq)]
pub enum StatisticsStmt {
    /// The items are columns and expressions; `from` must name one relation.
    Create { name: Option<QualifiedName>, if_not_exists: bool, kinds: Vec<String>, items: Vec<Expr>, from: Vec<QualifiedName> },
    Alter { name: QualifiedName, if_exists: bool, change: StatisticsChange },
    Drop { names: Vec<QualifiedName>, if_exists: bool, cascade: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatisticsChange {
    Rename(String),
    Owner(String),
    Schema(String),
    /// `None` is DEFAULT.
    Target(Option<i64>),
}
