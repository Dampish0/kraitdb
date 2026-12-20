//! Krait's SQL types and values, PostgreSQL's errors, and the rules for converting between them.
//!
//! Every function here may get user input, so none of them panics: a bad input gives a `SqlError`.

mod numeric;
mod ops;
mod text;

pub use numeric::Decimal;

pub use ops::{round_half_even, arithmetic, cast, compare, negate, ArithmeticOp};
pub use text::{format_float8, format_text, parse_text};

/// A SQL type that a value or an expression can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Bool,
    Int4,
    Int8,
    Float8,
    Text,
    Varchar,
    Bpchar,
    /// PostgreSQL's `numeric`, limited to 38 digits (see `Decimal`). Literals such as `1.5` and
    /// `sum(bigint)` produce it; columns of this type aren't supported yet.
    Numeric,
    /// The type of a string literal until its context gives it one, as in PostgreSQL.
    Unknown,
}

impl Type {
    /// The type's OID in PostgreSQL's `pg_type`, which clients see in a `RowDescription`.
    pub fn oid(self) -> u32 {
        match self {
            Type::Bool => 16,
            Type::Int8 => 20,
            Type::Int4 => 23,
            Type::Text => 25,
            Type::Float8 => 701,
            Type::Unknown => 705,
            Type::Bpchar => 1042,
            Type::Varchar => 1043,
            Type::Numeric => 1700,
        }
    }

    /// The type's storage size in `pg_type.typlen`: -1 for variable length, -2 for C strings.
    pub fn size(self) -> i16 {
        match self {
            Type::Bool => 1,
            Type::Int4 => 4,
            Type::Int8 | Type::Float8 => 8,
            Type::Text | Type::Varchar | Type::Bpchar | Type::Numeric => -1,
            Type::Unknown => -2,
        }
    }

    /// The name that PostgreSQL's error messages use.
    pub fn name(self) -> &'static str {
        match self {
            Type::Bool => "boolean",
            Type::Int4 => "integer",
            Type::Int8 => "bigint",
            Type::Float8 => "double precision",
            Type::Text => "text",
            Type::Bpchar => "character",
            Type::Varchar => "character varying",
            Type::Numeric => "numeric",
            Type::Unknown => "unknown",
        }
    }

    /// The type's name in `pg_type`, which PostgreSQL uses for a cast's column name (`int4`).
    pub fn internal_name(self) -> &'static str {
        match self {
            Type::Bool => "bool",
            Type::Int4 => "int4",
            Type::Int8 => "int8",
            Type::Float8 => "float8",
            Type::Text => "text",
            Type::Bpchar => "bpchar",
            Type::Varchar => "varchar",
            Type::Numeric => "numeric",
            Type::Unknown => "unknown",
        }
    }

    /// Whether values of the type are character strings.
    pub fn is_text(self) -> bool {
        matches!(self, Type::Text | Type::Varchar | Type::Bpchar | Type::Unknown)
    }

    /// Whether the type is a number.
    pub fn is_numeric(self) -> bool {
        matches!(self, Type::Int4 | Type::Int8 | Type::Float8 | Type::Numeric)
    }
}

/// A type as a column declares it: a type and, for `varchar(n)`, a maximum length in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnType {
    pub ty: Type,
    pub max_length: Option<u32>,
}

/// Looks up a type by the name that SQL gives it, already folded to lower case, with words
/// separated by one space: `integer`, `double precision`, `character varying`.
///
/// `Ok(None)` means that no such type exists, and an error means that Krait doesn't support it yet.
pub fn lookup_type(name: &str) -> Result<Option<Type>, SqlError> {
    let ty = match name {
        "boolean" | "bool" => Type::Bool,
        "integer" | "int" | "int4" => Type::Int4,
        "bigint" | "int8" => Type::Int8,
        "double precision" | "float8" | "float" => Type::Float8,
        "text" => Type::Text,
        "character" | "char" | "bpchar" => Type::Bpchar,
        "varchar" | "character varying" => Type::Varchar,
        "smallint" | "int2" | "real" | "float4" | "numeric" | "decimal"
        | "date" | "time" | "timestamp" | "timestamptz" | "interval" | "bytea" | "uuid" | "json" | "jsonb"
        | "serial" | "bigserial" | "smallserial" | "money" | "bit" | "bit varying" | "varbit" | "timetz"
        | "inet" | "cidr" | "macaddr" | "xml" | "point" | "oid" | "name" => {
            return Err(SqlError::new(codes::FEATURE_NOT_SUPPORTED, format!("type {} is not supported yet", name)));
        }
        _ => return Ok(None),
    };
    Ok(Some(ty))
}

/// A SQL value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int4(i32),
    Int8(i64),
    Float8(f64),
    /// A string of any text type: `text`, `varchar` or an unknown literal.
    Text(String),
    /// Storage keeps trailing spaces. Comparisons and casts to text ignore them.
    Bpchar(String),
    Numeric(Decimal),
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
}

/// An error with PostgreSQL's fields: a SQLSTATE code, a message, and where in the query it is.
#[derive(Debug, Clone, PartialEq)]
pub struct SqlError {
    pub code: &'static str,
    pub message: String,
    /// A byte offset into the query text, which the server turns into a character position.
    pub position: Option<usize>,
    /// PostgreSQL's `DETAIL` field, such as "Key (id)=(1) already exists.".
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub context: Option<String>,
    /// A user-supplied SQLSTATE in RAISE need not be a built-in code.
    pub custom_code: Option<String>,
}

impl SqlError {
    pub fn state(&self) -> &str { self.custom_code.as_deref().unwrap_or(self.code) }

    pub fn new(code: &'static str, message: String) -> SqlError {
        SqlError { code, message, position: None, detail: None, hint: None, context: None, custom_code: None }
    }

    pub fn at(code: &'static str, message: String, position: usize) -> SqlError {
        SqlError { code, message, position: Some(position), detail: None, hint: None, context: None, custom_code: None }
    }

    pub fn with_detail(mut self, detail: String) -> SqlError {
        self.detail = Some(detail);
        self
    }

    /// Gives the error a position if it has none yet.
    pub fn or_at(mut self, position: usize) -> SqlError {
        if self.position.is_none() {
            self.position = Some(position);
        }
        self
    }
}

/// The SQLSTATE codes that Krait reports, with PostgreSQL's names.
pub mod codes {
    pub const WARNING: &str = "01000";
    pub const NO_ACTIVE_SQL_TRANSACTION: &str = "25P01";
    pub const FEATURE_NOT_SUPPORTED: &str = "0A000";
    pub const PROTOCOL_VIOLATION: &str = "08P01";
    pub const STRING_DATA_RIGHT_TRUNCATION: &str = "22001";
    pub const NUMERIC_VALUE_OUT_OF_RANGE: &str = "22003";
    pub const DIVISION_BY_ZERO: &str = "22012";
    pub const CHARACTER_NOT_IN_REPERTOIRE: &str = "22021";
    pub const INVALID_TEXT_REPRESENTATION: &str = "22P02";
    pub const INVALID_PARAMETER_VALUE: &str = "22023";
    pub const INVALID_SCHEMA_NAME: &str = "3F000";
    pub const UNDEFINED_PARAMETER: &str = "42P02";
    pub const INVALID_ROW_COUNT_IN_LIMIT_CLAUSE: &str = "2201W";
    pub const INVALID_ROW_COUNT_IN_RESULT_OFFSET_CLAUSE: &str = "2201X";
    pub const NOT_NULL_VIOLATION: &str = "23502";
    pub const UNIQUE_VIOLATION: &str = "23505";
    pub const SYNTAX_ERROR: &str = "42601";
    pub const UNDEFINED_COLUMN: &str = "42703";
    pub const UNDEFINED_TABLE: &str = "42P01";
    pub const UNDEFINED_FUNCTION: &str = "42883";
    pub const UNDEFINED_OBJECT: &str = "42704";
    pub const DUPLICATE_TABLE: &str = "42P07";
    pub const DUPLICATE_COLUMN: &str = "42701";
    pub const AMBIGUOUS_COLUMN: &str = "42702";
    pub const AMBIGUOUS_FUNCTION: &str = "42725";
    pub const DATATYPE_MISMATCH: &str = "42804";
    pub const CANNOT_COERCE: &str = "42846";
    pub const INVALID_COLUMN_REFERENCE: &str = "42P10";
    pub const GROUPING_ERROR: &str = "42803";
    pub const SYNTAX_ERROR_OR_ACCESS_RULE_VIOLATION: &str = "42000";
    pub const INVALID_TABLE_DEFINITION: &str = "42P16";
    pub const STATEMENT_TOO_COMPLEX: &str = "54001";
    pub const PROGRAM_LIMIT_EXCEEDED: &str = "54000";
    pub const TOO_MANY_COLUMNS: &str = "54011";
    pub const INVALID_ESCAPE_CHARACTER: &str = "22019";
    pub const INVALID_ESCAPE_SEQUENCE: &str = "22025";
    pub const INVALID_ARGUMENT_FOR_POWER_FUNCTION: &str = "2201F";
    pub const INVALID_ARGUMENT_FOR_LOG: &str = "2201E";
    pub const INTERNAL_ERROR: &str = "XX000";
    pub const SUCCESSFUL_COMPLETION: &str = "00000";
    pub const DUPLICATE_OBJECT_NOTICE: &str = "42P07";
}

/// Enforce character(n) in characters. Only an explicit cast may discard
/// non-space characters. The declared length was checked by resolve_type.
pub fn bpchar(s: &str, n: usize, explicit: bool) -> Result<Value, SqlError> {
    if n > 10485760 {
        return Err(SqlError::new(codes::INVALID_PARAMETER_VALUE, String::from("length for type char cannot exceed 10485760")));
    }
    let mut chars = s.chars();
    let mut out: String = chars.by_ref().take(n).collect();
    if !explicit && chars.any(|c| c != ' ') {
        return Err(SqlError::new(codes::STRING_DATA_RIGHT_TRUNCATION, format!("value too long for type character({})", n)));
    }
    for _ in out.chars().count()..n { out.push(' '); }
    Ok(Value::Bpchar(out))
}
