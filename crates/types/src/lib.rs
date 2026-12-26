//! rattleDB's SQL types and values, PostgreSQL's errors, and the rules for converting between them.
//!
//! Every function here may get user input, so none of them panics: a bad input gives a `SqlError`.

mod payload;
pub mod search;
pub use fts;
pub use xml;
pub mod spans;
pub mod money;
pub mod geometry;
pub mod arrays;
pub use builtins::uuid::Uuid;
pub use builtins::bits::{Bits, fit as fit_bits, MAX_BITS};
pub use builtins::hstore::Hstore;
pub use ltree::{lca as ltree_lca, Lquery, Ltree, Ltxtquery};
pub use net::{Inet, Kind as NetKind, MacAddr, MacAddr8};
pub use array::Array;
mod ops;
mod text;

pub use numeric::Numeric;
pub use datetime::{Kind as TimeKind, Temporal, Session as Clock, Style, Dates, Order, Intervals, Zone, set_zone_directory, zone_abbrevs, zone_names};
pub use datetime::{interval_fields, temporal_modify, from_unix_micros, INTERVAL_ALL_FIELDS, INTERVAL_ANY_PRECISION};
pub use json::{Json, Jsonb, JsonPath};
pub use sqlbase::{codes, invalid_utf8, utf8, SqlError, format_float8};
pub use payload::{receive, send, record, labelled_xml};
pub use arrays::hstore_from_array;

pub use ops::{timetz_key, round_half_even, arithmetic, cast, cast_in, type_of, compare, negate, ArithmeticOp};
pub use text::{MAX_TEXT, printable, sized, within, format_in, format_json, format_text, parse_in, parse_text, settled, xml_value};
pub use text::parse_interval_of;

/// A SQL type that a value or an expression can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Bool,
    Bytea,
    Int8,
    Int2,
    Int4,
    Text,
    Json,
    Cidr,
    Float4,
    Float8,
    Macaddr8,
    Macaddr,
    Inet,
    Bpchar,
    Varchar,
    Date,
    Time,
    Timestamp,
    Timestamptz,
    Interval,
    Timetz,
    Numeric,
    Uuid,
    Jsonb,
    Int4Range,
    NumRange,
    TsRange,
    TstzRange,
    DateRange,
    Int8Range,
    JsonPath,
    Int4Multi,
    NumMulti,
    TsMulti,
    TstzMulti,
    DateMulti,
    Int8Multi,
    /// Scalar OID, independent of rank. Nested array OIDs are never accepted.
    Array(u32),
    /// A named enum or composite. The catalog allocates its array OID next.
    Named(u32),
    Unknown,
    /// A transaction id, as `xmin` shows it.
    Xid,
    /// A row's physical address, as `ctid` shows it.
    Tid,
    /// The citext extension's case-insensitive string.
    Citext,
    /// A document prepared for full-text search.
    TsVector,
    /// A full-text search query.
    TsQuery,
    /// A text search configuration, by name.
    Regconfig,
    /// A text search dictionary, by name.
    Regdictionary,
    /// `bit(n)`, a string of exactly `n` bits.
    Bit,
    /// `bit varying(n)`.
    Varbit,
    /// The hstore extension's set of key and value pairs.
    Hstore,
    /// The ltree extension's label path, its pattern and its label search.
    Ltree,
    Lquery,
    Ltxtquery,
    /// A currency amount in cents.
    Money,
    Point,
    /// A line segment.
    Lseg,
    /// An open or closed chain of points.
    Path,
    /// `box`, under a name that does not hide `Box`.
    Rect,
    Polygon,
    /// An infinite line.
    Line,
    Circle,
    /// XML text, checked for being well formed.
    Xml,
}

// Scalar and array metadata from pg_type. Keep the two OIDs together so
// catalog, parameters, COPY and result descriptors cannot drift apart.
type Meta = (u32, u32, i16, &'static str, &'static str, &'static str, &'static str);

/// The OID of the array type of the named type `oid`: the next one, except for
/// the row types of tablefunc, whose fixed OIDs follow each other.
pub fn array_oid(oid: u32) -> u32 {
    match oid { 16231..=16233 => oid.saturating_add(10), _ => oid.saturating_add(1) }
}

/// The named type whose array type would have this OID.
pub fn element_oid(oid: u32) -> u32 {
    match oid { 16241..=16243 => oid.saturating_sub(10), 16232..=16234 => 0, _ => oid.saturating_sub(1) }
}

impl Type {
    fn meta(self) -> Meta {
        match self {
            Type::Bool => (16, 1000, 1, "bool", "boolean", "_bool", "boolean[]"),
            Type::Bytea => (17, 1001, -1, "bytea", "bytea", "_bytea", "bytea[]"),
            Type::Tid => (27, 1010, 6, "tid", "tid", "_tid", "tid[]"),
            Type::Xid => (28, 1011, 4, "xid", "xid", "_xid", "xid[]"),
            Type::Bit => (1560, 1561, -1, "bit", "bit", "_bit", "bit[]"),
            Type::Varbit => (1562, 1563, -1, "varbit", "bit varying", "_varbit", "bit varying[]"),
            Type::Point => (600, 1017, 16, "point", "point", "_point", "point[]"),
            Type::Lseg => (601, 1018, 32, "lseg", "lseg", "_lseg", "lseg[]"),
            Type::Path => (602, 1019, -1, "path", "path", "_path", "path[]"),
            Type::Rect => (603, 1020, 32, "box", "box", "_box", "box[]"),
            Type::Polygon => (604, 1027, -1, "polygon", "polygon", "_polygon", "polygon[]"),
            Type::Line => (628, 629, 24, "line", "line", "_line", "line[]"),
            Type::Circle => (718, 719, 24, "circle", "circle", "_circle", "circle[]"),
            Type::Money => (790, 791, 8, "money", "money", "_money", "money[]"),
            Type::Xml => (142, 143, -1, "xml", "xml", "_xml", "xml[]"),
            Type::Int8 => (20, 1016, 8, "int8", "bigint", "_int8", "bigint[]"),
            Type::Int2 => (21, 1005, 2, "int2", "smallint", "_int2", "smallint[]"),
            Type::Int4 => (23, 1007, 4, "int4", "integer", "_int4", "integer[]"),
            Type::Text => (25, 1009, -1, "text", "text", "_text", "text[]"),
            Type::Citext => (15500, 15501, -1, "citext", "citext", "_citext", "citext[]"),
            Type::Hstore => (15502, 15503, -1, "hstore", "hstore", "_hstore", "hstore[]"),
            Type::Ltree => (16330, 16331, -1, "ltree", "ltree", "_ltree", "ltree[]"),
            Type::Lquery => (16332, 16333, -1, "lquery", "lquery", "_lquery", "lquery[]"),
            Type::Ltxtquery => (16334, 16335, -1, "ltxtquery", "ltxtquery", "_ltxtquery", "ltxtquery[]"),
            Type::Json => (114, 199, -1, "json", "json", "_json", "json[]"),
            Type::Cidr => (650, 651, -1, "cidr", "cidr", "_cidr", "cidr[]"),
            Type::Float4 => (700, 1021, 4, "float4", "real", "_float4", "real[]"),
            Type::Float8 => (701, 1022, 8, "float8", "double precision", "_float8", "double precision[]"),
            Type::Macaddr8 => (774, 775, 8, "macaddr8", "macaddr8", "_macaddr8", "macaddr8[]"),
            Type::Macaddr => (829, 1040, 6, "macaddr", "macaddr", "_macaddr", "macaddr[]"),
            Type::Inet => (869, 1041, -1, "inet", "inet", "_inet", "inet[]"),
            Type::Bpchar => (1042, 1014, -1, "bpchar", "character", "_bpchar", "character[]"),
            Type::Varchar => (1043, 1015, -1, "varchar", "character varying", "_varchar", "character varying[]"),
            Type::Date => (1082, 1182, 4, "date", "date", "_date", "date[]"),
            Type::Time => (1083, 1183, 8, "time", "time without time zone", "_time", "time without time zone[]"),
            Type::Timestamp => (1114, 1115, 8, "timestamp", "timestamp without time zone", "_timestamp", "timestamp without time zone[]"),
            Type::Timestamptz => (1184, 1185, 8, "timestamptz", "timestamp with time zone", "_timestamptz", "timestamp with time zone[]"),
            Type::Interval => (1186, 1187, 16, "interval", "interval", "_interval", "interval[]"),
            Type::Timetz => (1266, 1270, 12, "timetz", "time with time zone", "_timetz", "time with time zone[]"),
            Type::Numeric => (1700, 1231, -1, "numeric", "numeric", "_numeric", "numeric[]"),
            Type::Uuid => (2950, 2951, 16, "uuid", "uuid", "_uuid", "uuid[]"),
            Type::TsVector => (3614, 3643, -1, "tsvector", "tsvector", "_tsvector", "tsvector[]"),
            Type::TsQuery => (3615, 3645, -1, "tsquery", "tsquery", "_tsquery", "tsquery[]"),
            Type::Regconfig => (3734, 3735, 4, "regconfig", "regconfig", "_regconfig", "regconfig[]"),
            Type::Regdictionary => (3769, 3770, 4, "regdictionary", "regdictionary", "_regdictionary", "regdictionary[]"),
            Type::Jsonb => (3802, 3807, -1, "jsonb", "jsonb", "_jsonb", "jsonb[]"),
            Type::Int4Range => (3904, 3905, -1, "int4range", "int4range", "_int4range", "int4range[]"),
            Type::NumRange => (3906, 3907, -1, "numrange", "numrange", "_numrange", "numrange[]"),
            Type::TsRange => (3908, 3909, -1, "tsrange", "tsrange", "_tsrange", "tsrange[]"),
            Type::TstzRange => (3910, 3911, -1, "tstzrange", "tstzrange", "_tstzrange", "tstzrange[]"),
            Type::DateRange => (3912, 3913, -1, "daterange", "daterange", "_daterange", "daterange[]"),
            Type::Int8Range => (3926, 3927, -1, "int8range", "int8range", "_int8range", "int8range[]"),
            Type::JsonPath => (4072, 4073, -1, "jsonpath", "jsonpath", "_jsonpath", "jsonpath[]"),
            Type::Int4Multi => (4451, 6150, -1, "int4multirange", "int4multirange", "_int4multirange", "int4multirange[]"),
            Type::NumMulti => (4532, 6151, -1, "nummultirange", "nummultirange", "_nummultirange", "nummultirange[]"),
            Type::TsMulti => (4533, 6152, -1, "tsmultirange", "tsmultirange", "_tsmultirange", "tsmultirange[]"),
            Type::TstzMulti => (4534, 6153, -1, "tstzmultirange", "tstzmultirange", "_tstzmultirange", "tstzmultirange[]"),
            Type::DateMulti => (4535, 6155, -1, "datemultirange", "datemultirange", "_datemultirange", "datemultirange[]"),
            Type::Int8Multi => (4536, 6157, -1, "int8multirange", "int8multirange", "_int8multirange", "int8multirange[]"),
            Type::Named(oid) => (oid,array_oid(oid),-1,"record","record","_record","record[]"),
            Type::Array(oid) => {
                if let Some(t) = Self::scalar(oid) {
                    let m = t.meta();
                    return (m.1, 0, -1, m.5, m.6, "", "");
                }
                (0, 0, -1, "", "", "", "")
            }
            Type::Unknown => (705, 0, -2, "unknown", "unknown", "", ""),
        }
    }

    pub fn oid(self) -> u32 { self.meta().0 }
    pub fn size(self) -> i16 { self.meta().2 }
    pub fn internal_name(self) -> &'static str { self.meta().3 }
    pub fn name(self) -> &'static str { self.meta().4 }
    pub fn element(self) -> Option<Type> {
        match self { Type::Array(oid) => Self::scalar(oid), _ => None }
    }
    pub fn array(self) -> Type {
        match self { Type::Array(_) => self, Type::Unknown => Type::Array(25), t => Type::Array(t.oid()) }
    }
    pub fn scalar(oid: u32) -> Option<Type> {
        Some(match oid {
            16 => Type::Bool,
            17 => Type::Bytea,
            20 => Type::Int8,
            21 => Type::Int2,
            23 => Type::Int4,
            25 => Type::Text,
            27 => Type::Tid,
            28 => Type::Xid,
            114 => Type::Json,
            142 => Type::Xml,
            650 => Type::Cidr,
            // Anonymous rows, so that `record[]` has an element type.
            2249 => Type::Named(2249),
            700 => Type::Float4,
            701 => Type::Float8,
            774 => Type::Macaddr8,
            829 => Type::Macaddr,
            869 => Type::Inet,
            1042 => Type::Bpchar,
            1043 => Type::Varchar,
            1082 => Type::Date,
            1083 => Type::Time,
            1114 => Type::Timestamp,
            1184 => Type::Timestamptz,
            1186 => Type::Interval,
            1266 => Type::Timetz,
            790 => Type::Money,
            600 => Type::Point,
            601 => Type::Lseg,
            602 => Type::Path,
            603 => Type::Rect,
            604 => Type::Polygon,
            628 => Type::Line,
            718 => Type::Circle,
            1560 => Type::Bit,
            1562 => Type::Varbit,
            1700 => Type::Numeric,
            2950 => Type::Uuid,
            15500 => Type::Citext,
            15502 => Type::Hstore,
            16330 => Type::Ltree,
            16332 => Type::Lquery,
            16334 => Type::Ltxtquery,
            3614 => Type::TsVector,
            3615 => Type::TsQuery,
            3734 => Type::Regconfig,
            3769 => Type::Regdictionary,
            3802 => Type::Jsonb,
            3904 => Type::Int4Range,
            3906 => Type::NumRange,
            3908 => Type::TsRange,
            3910 => Type::TstzRange,
            3912 => Type::DateRange,
            3926 => Type::Int8Range,
            4072 => Type::JsonPath,
            4451 => Type::Int4Multi,
            4532 => Type::NumMulti,
            4533 => Type::TsMulti,
            4534 => Type::TstzMulti,
            4535 => Type::DateMulti,
            4536 => Type::Int8Multi,
            // The row types of tablefunc, which have fixed OIDs.
            16231..=16233 => Type::Named(oid),
            n if n >= 16384 => Type::Named(n),
            _ => return None,
        })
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
            16 | 20 | 23 | 25 | 701 | 1042 | 1043 => None,
            1000 => Some(Type::Array(16)),
            1010 => Some(Type::Array(27)),
            1011 => Some(Type::Array(28)),
            2287 => Some(Type::Array(2249)),
            1001 => Some(Type::Array(17)),
            1016 => Some(Type::Array(20)),
            1005 => Some(Type::Array(21)),
            1007 => Some(Type::Array(23)),
            1009 => Some(Type::Array(25)),
            199 => Some(Type::Array(114)),
            651 => Some(Type::Array(650)),
            1021 => Some(Type::Array(700)),
            1022 => Some(Type::Array(701)),
            775 => Some(Type::Array(774)),
            1040 => Some(Type::Array(829)),
            1041 => Some(Type::Array(869)),
            1014 => Some(Type::Array(1042)),
            1015 => Some(Type::Array(1043)),
            1182 => Some(Type::Array(1082)),
            1183 => Some(Type::Array(1083)),
            1115 => Some(Type::Array(1114)),
            1185 => Some(Type::Array(1184)),
            1187 => Some(Type::Array(1186)),
            1270 => Some(Type::Array(1266)),
            791 => Some(Type::Array(790)),
            1017 => Some(Type::Array(600)),
            1018 => Some(Type::Array(601)),
            1019 => Some(Type::Array(602)),
            1020 => Some(Type::Array(603)),
            1027 => Some(Type::Array(604)),
            629 => Some(Type::Array(628)),
            719 => Some(Type::Array(718)),
            1561 => Some(Type::Array(1560)),
            1563 => Some(Type::Array(1562)),
            1231 => Some(Type::Array(1700)),
            2951 => Some(Type::Array(2950)),
            3643 => Some(Type::Array(3614)),
            3645 => Some(Type::Array(3615)),
            3735 => Some(Type::Array(3734)),
            3770 => Some(Type::Array(3769)),
            3807 => Some(Type::Array(3802)),
            3905 => Some(Type::Array(3904)),
            15501 => Some(Type::Array(15500)),
            15503 => Some(Type::Array(15502)),
            143 => Some(Type::Array(142)),
            16331 => Some(Type::Array(16330)),
            16333 => Some(Type::Array(16332)),
            16335 => Some(Type::Array(16334)),
            16241..=16243 => Some(Type::Array(element_oid(oid))),
            3907 => Some(Type::Array(3906)),
            3909 => Some(Type::Array(3908)),
            3911 => Some(Type::Array(3910)),
            3913 => Some(Type::Array(3912)),
            3927 => Some(Type::Array(3926)),
            4073 => Some(Type::Array(4072)),
            6150 => Some(Type::Array(4451)),
            6151 => Some(Type::Array(4532)),
            6152 => Some(Type::Array(4533)),
            6153 => Some(Type::Array(4534)),
            6155 => Some(Type::Array(4535)),
            6157 => Some(Type::Array(4536)),
            n if n >= 16384 => None,
            _ => Self::scalar(oid),
        }
    }

    /// Whether values of the type are character strings.
    pub fn is_text(self) -> bool {
        matches!(self, Type::Text | Type::Varchar | Type::Bpchar | Type::Citext | Type::Unknown)
    }

    /// Whether the type is `bit` or `bit varying`.
    pub fn is_bits(self) -> bool { matches!(self, Type::Bit | Type::Varbit) }

    /// Whether the type is a number.
    pub fn is_numeric(self) -> bool {
        matches!(self, Type::Int2 | Type::Int4 | Type::Int8 | Type::Float4 | Type::Float8 | Type::Numeric)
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
/// `Ok(None)` means that no such type exists, and an error means that rattleDB doesn't support it yet.
pub fn lookup_type(name: &str) -> Result<Option<Type>, SqlError> {
    let scalar = name.trim_end_matches("[]");
    let array = scalar != name || scalar.starts_with('_');
    let ty = match scalar.strip_prefix('_').unwrap_or(scalar) {
        "boolean" | "bool" => Type::Bool,
        "integer" | "int" | "int4" => Type::Int4,
        "bigint" | "int8" => Type::Int8,
        "double precision" | "float8" | "float" => Type::Float8,
        "text" => Type::Text,
        // The engine hides it until the extension is installed.
        "citext" => Type::Citext,
        "hstore" => Type::Hstore,
        "ltree" => Type::Ltree,
        "lquery" => Type::Lquery,
        "ltxtquery" => Type::Ltxtquery,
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
        "xml" => Type::Xml,
        "jsonb" => Type::Jsonb,
        "jsonpath" => Type::JsonPath,
        "tsvector" => Type::TsVector,
        "tsquery" => Type::TsQuery,
        "regconfig" => Type::Regconfig,
        "regdictionary" => Type::Regdictionary,
        "xid" => Type::Xid,
        "tid" => Type::Tid,
        "smallint" | "int2" => Type::Int2,
        "real" | "float4" => Type::Float4,
        "bytea" => Type::Bytea,
        "cidr" => Type::Cidr,
        "macaddr8" => Type::Macaddr8,
        "macaddr" => Type::Macaddr,
        "inet" => Type::Inet,
        "uuid" => Type::Uuid,
        "money" => Type::Money,
        "point" => Type::Point,
        "lseg" => Type::Lseg,
        "path" => Type::Path,
        "box" => Type::Rect,
        "polygon" => Type::Polygon,
        "line" => Type::Line,
        "circle" => Type::Circle,
        "bit" => Type::Bit,
        "bit varying" | "varbit" => Type::Varbit,
        "int4range" => Type::Int4Range,
        "numrange" => Type::NumRange,
        "tsrange" => Type::TsRange,
        "tstzrange" => Type::TstzRange,
        "daterange" => Type::DateRange,
        "int8range" => Type::Int8Range,
        "int4multirange" => Type::Int4Multi,
        "nummultirange" => Type::NumMulti,
        "tsmultirange" => Type::TsMulti,
        "tstzmultirange" => Type::TstzMulti,
        "datemultirange" => Type::DateMulti,
        "int8multirange" => Type::Int8Multi,
        "serial" | "bigserial" | "smallserial"
        | "oid" | "name" => {
            return Err(SqlError::new(codes::FEATURE_NOT_SUPPORTED, format!("type {} is not supported yet", name)));
        }
        _ => return Ok(None),
    };
    Ok(Some(if array { ty.array() } else { ty }))
}

/// The field names of an anonymous record; `None` shows as `f1`, `f2`, ...
pub type FieldNames = Option<std::sync::Arc<[String]>>;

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
    /// Stored as written; comparisons ignore case.
    Citext(String),
    TsVector(Box<fts::Vector>),
    TsQuery(Box<fts::Query>),
    Number(Numeric),
    Temporal(Temporal),
    Timetz(Temporal, Zone),
    Json(Json),
    Jsonb(Jsonb),
    JsonPath(JsonPath),
    Int2(i16),
    Float4(f32),
    Bytea(Vec<u8>),
    Uuid(Uuid),
    Inet(Inet),
    Cidr(Inet),
    Macaddr(MacAddr),
    Macaddr8(MacAddr8),
    Bit(Bits),
    Varbit(Bits),
    Hstore(Hstore),
    Ltree(Ltree),
    Lquery(Box<Lquery>),
    Ltxtquery(Box<Ltxtquery>),
    /// Cents.
    Money(i64),
    /// The text as written; see the `xml` crate.
    Xml(String),
    Geo(Box<builtins::geo::Geo>),
    Xid(u32),
    /// Block and 1-based line pointer.
    Tid(u32,u16),
    Range(Type, Box<spans::Span>),
    Array(Type, Box<Array<Value>>),
    /// Executor-only anonymous record for recursive SEARCH and CYCLE.
    /// Keep the typed fields until output so sorting respects field types.
    SearchRecord(Vec<Value>),
    /// Declaration order is independent of the label's lexical order.
    Enum(u32,u32,String),
    /// A composite value: its type oid, its fields and, only for an anonymous
    /// record that has them, the field names JSON shows.
    Record(u32,Vec<(Type,Value)>,FieldNames),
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
