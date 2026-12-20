//! The syntax tree that the parser produces. Positions are byte offsets into the query text.

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    Select(Select),
    Insert(Insert),
    Update(Update),
    Delete(Delete),
    CreateTable(CreateTable),
    DropTable(DropTable),
    Begin,
    Commit,
    Rollback,
}

/// A name and where it appears.
#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub position: usize,
}

/// A possibly schema-qualified name, such as `t` or `public.t`.
#[derive(Debug, Clone, PartialEq)]
pub struct QualifiedName {
    pub schema: Option<String>,
    pub name: String,
    pub position: usize,
}

/// A type as written, with multi-word names joined by one space (`double precision`) and
/// synonyms of the same spelling family normalized (`char varying` → `character varying`).
#[derive(Debug, Clone, PartialEq)]
pub struct TypeName {
    pub name: String,
    pub modifiers: Vec<i64>,
    pub position: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDef {
    pub name: Ident,
    pub type_name: TypeName,
    pub not_null: bool,
    pub primary_key: bool,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateTable {
    pub name: QualifiedName,
    pub if_not_exists: bool,
    pub columns: Vec<ColumnDef>,
    /// A table constraint `PRIMARY KEY (a, b)`.
    pub primary_key: Option<Vec<Ident>>,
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
    DefaultValues,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Insert {
    pub table: QualifiedName,
    pub columns: Option<Vec<Ident>>,
    pub source: InsertSource,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRef {
    pub name: QualifiedName,
    pub alias: Option<String>,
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

#[derive(Debug, Clone, PartialEq)]
pub struct Select {
    pub items: Vec<SelectItem>,
    pub from: Option<TableRef>,
    pub filter: Option<Expr>,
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
    pub table: TableRef,
    pub assignments: Vec<Assignment>,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Delete {
    pub table: TableRef,
    pub filter: Option<Expr>,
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

#[derive(Debug, Clone, PartialEq)]
pub enum UnaryOp {
    Not,
    Minus,
    Plus,
    /// An operator that Krait doesn't know, kept so the error can name it.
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
pub enum ExprKind {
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
    InList { operand: Box<Expr>, list: Vec<Expr>, negated: bool },
    Like { operand: Box<Expr>, pattern: Box<Expr>, escape: Option<Box<Expr>>, negated: bool, case_insensitive: bool },
    Cast { operand: Box<Expr>, type_name: TypeName },
    /// A function call; `star` is `count(*)`. The name is lower case without `pg_catalog.`.
    Function { name: String, args: Vec<Expr>, star: bool },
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
            ExprKind::Null | ExprKind::Bool(_) | ExprKind::Number(_) | ExprKind::String(_) | ExprKind::Default => 0,
            ExprKind::Column { .. } => 0,
            ExprKind::Unary { operand, .. } => h(operand),
            ExprKind::Binary { left, right, .. } => h(left).max(h(right)),
            ExprKind::IsNull { operand, .. } | ExprKind::IsBool { operand, .. } => h(operand),
            ExprKind::IsDistinctFrom { left, right, .. } => h(left).max(h(right)),
            ExprKind::Between { operand, low, high, .. } => h(operand).max(h(low)).max(h(high)),
            ExprKind::InList { operand, list, .. } => list.iter().map(h).fold(h(operand), usize::max),
            ExprKind::Like { operand, pattern, escape, .. } => h(operand).max(h(pattern)).max(opt(escape)),
            ExprKind::Cast { operand, .. } => h(operand),
            ExprKind::Function { args, .. } => args.iter().map(h).fold(0, usize::max),
            ExprKind::Case { operand, whens, else_result } => whens
                .iter()
                .map(|w| w.condition.height.max(w.result.height))
                .fold(opt(operand).max(opt(else_result)), usize::max),
        }
    }
}
