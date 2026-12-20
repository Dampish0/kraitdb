//! Krait's SQL types and values, PostgreSQL's errors, and the rules for converting between them.
//!
//! Every function here may get user input, so none of them panics: a bad input gives a `SqlError`.

mod payload;
mod ops;
mod text;

pub use numeric::Numeric;
pub use datetime::{Kind as TimeKind, Temporal, Session as Clock, Zone};
pub use json::{Json, Jsonb, JsonPath};
pub use sqlbase::{codes, SqlError, format_float8};
pub use payload::{receive, send};

pub use ops::{timetz_key, round_half_even, arithmetic, cast, cast_in, type_of, compare, negate, ArithmeticOp};
pub use text::{format_in, format_text, parse_in, parse_text};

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
    Numeric,
    Date,
    Time,
    Timestamp,
    Timestamptz,
    Timetz,
    Interval,
    Json,
    Jsonb,
    JsonPath,
    TextArray,
    /// The type of a string literal until its context gives it one, as in PostgreSQL.
    Unknown,
}

impl Type {
    /// The type's OID in PostgreSQL's `pg_type`, which clients see in a `RowDescription`.
    pub fn oid(self) -> u32 {
        match self {
            Type::Date => 1082,
            Type::Time => 1083,
            Type::Timetz => 1266,
            Type::Timestamp => 1114,
            Type::Timestamptz => 1184,
            Type::Interval => 1186,
            Type::Json => 114,
            Type::Jsonb => 3802,
            Type::JsonPath => 4072,
            Type::TextArray => 1009,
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
            Type::Date => 4,
            Type::Time => 8,
            Type::Timetz => 12,
            Type::Timestamp => 8,
            Type::Timestamptz => 8,
            Type::Interval => 16,
            Type::Json => -1,
            Type::Jsonb => -1,
            Type::JsonPath => -1,
            Type::TextArray => -1,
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
            Type::Date => "date",
            Type::Time => "time without time zone",
            Type::Timetz => "time with time zone",
            Type::Timestamp => "timestamp without time zone",
            Type::Timestamptz => "timestamp with time zone",
            Type::Interval => "interval",
            Type::Json => "json",
            Type::Jsonb => "jsonb",
            Type::JsonPath => "jsonpath",
            Type::TextArray => "text[]",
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
            Type::Date => "date",
            Type::Time => "time",
            Type::Timetz => "timetz",
            Type::Timestamp => "timestamp",
            Type::Timestamptz => "timestamptz",
            Type::Interval => "interval",
            Type::Json => "json",
            Type::Jsonb => "jsonb",
            Type::JsonPath => "jsonpath",
            Type::TextArray => "_text",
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

    pub fn temporal(self) -> Option<TimeKind> {
        match self {
            Type::Date => Some(TimeKind::Date),
            Type::Time => Some(TimeKind::Time),
            Type::Timestamp => Some(TimeKind::Timestamp),
            Type::Timestamptz => Some(TimeKind::Timestamptz),
            Type::Interval => Some(TimeKind::Interval),
            _ => None,
        }
    }

    pub fn extended(oid: u32) -> Option<Type> {
        match oid {
            1700 => Some(Type::Numeric),
            1082 => Some(Type::Date),
            1083 => Some(Type::Time),
            1266 => Some(Type::Timetz),
            1114 => Some(Type::Timestamp),
            1184 => Some(Type::Timestamptz),
            1186 => Some(Type::Interval),
            114 => Some(Type::Json),
            3802 => Some(Type::Jsonb),
            4072 => Some(Type::JsonPath),
            1009 => Some(Type::TextArray),
            _ => None,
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
        "numeric" | "decimal" => Type::Numeric,
        "date" => Type::Date,
        "timetz" | "time with time zone" => Type::Timetz,
        "time" | "time without time zone" => Type::Time,
        "timestamp" | "timestamp without time zone" => Type::Timestamp,
        "timestamptz" | "timestamp with time zone" => Type::Timestamptz,
        "interval" => Type::Interval,
        "json" => Type::Json,
        "jsonb" => Type::Jsonb,
        "jsonpath" => Type::JsonPath,
        "text[]" | "_text" => Type::TextArray,
        "smallint" | "int2" | "real" | "float4" | "bytea" | "uuid"
        | "serial" | "bigserial" | "smallserial" | "money" | "bit" | "bit varying" | "varbit"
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
    Number(Numeric),
    Temporal(Temporal),
    Timetz(Temporal, Zone),
    Json(Json),
    Jsonb(Jsonb),
    JsonPath(JsonPath),
    TextArray(Vec<Option<String>>),
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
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

/// Input adapter for callers constructing a version-one row fixture.
/// The live value has only one numeric representation.
pub struct Decimal {
    pub mantissa: i128,
    pub scale: u32,
}

impl Value {
    #[allow(non_snake_case)]
    pub fn Numeric(d: Decimal) -> Value {
        let s = format!("{}e-{}",d.mantissa,d.scale);
        Numeric::parse(&s).map(Value::Number).unwrap_or(Value::Null)
    }
}
