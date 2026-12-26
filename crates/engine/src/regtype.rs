//! The names that `regtype` and the other `reg*` types read. A type is written
//! as in a declaration, with a modifier that is checked and then dropped.
use super::*;
use crate::builtin::{fields, object, type_oid};

/// A type expression that names no type, as text input says it.
fn no_type(name: &str) -> SqlError { SqlError::new("42704",format!("type \"{}\" does not exist",name)) }

/// The array of the built-in type `id`, which is itself if it is one.
fn array_of(id: u32) -> Option<u32> {
    let internal = fields(syscat::metadata::TYPES,id).or_else(|| fields(syscat::metadata::COMPOSITES,id))?.split('|').nth(1)?;
    if internal.starts_with('_') { return Some(id); }
    type_oid(&format!("_{}",internal))
}

impl Engine {
    /// The OID of the type that `s` spells and its modifier as `atttypmod`
    /// counts it, or -1; `None` if there is no such type. As PostgreSQL's
    /// `parseTypeString`, a syntax or modifier error is an error even for
    /// `to_regtype`.
    pub(super) fn type_expression(&self,s: &str) -> Result<Option<(u32,i32)>,SqlError> {
        let t = sql::parse_type(s).map_err(|mut e| {
            e.position = None;
            if s.trim().is_empty() { e.message = format!("invalid type name \"{}\"",s); }
            else { e.context = Some(format!("invalid type name \"{}\"",s)); }
            e
        })?;
        let (name,array) = t.name.strip_suffix("[]").map_or((t.name.as_str(),false),|n| (n,true));
        // `char` is `character`, but behind its schema the catalog's one-byte type.
        let written = s.trim().to_ascii_lowercase();
        let internal = written.strip_prefix("pg_catalog.").map_or(false,|w| w.strip_suffix("[]").unwrap_or(w) == "char");
        let name = if internal { "char" } else { name };
        // Only a quoted name keeps capitals, and it names no built-in type.
        let plain = !name.bytes().any(|b| b.is_ascii_uppercase());
        let (space,local) = name.split_once('.').map_or((None,name),|(s,n)| (Some(s),n));
        let (local,listed) = match local {
            "_hstore" | "_citext" | "_ltree" | "_lquery" | "_ltxtquery" => (local.trim_start_matches('_'),true),
            _ => (local,array),
        };
        let extension = match local {
            "hstore" if self.extension_reached("hstore",space) => Some(if listed { Type::Hstore.array() } else { Type::Hstore }),
            "citext" if self.extension_reached("citext",space) => Some(if listed { Type::Citext.array() } else { Type::Citext }),
            "ltree" | "lquery" | "ltxtquery" if self.extension_reached("ltree",space) => {
                let ty = match local { "ltree" => Type::Ltree, "lquery" => Type::Lquery, _ => Type::Ltxtquery };
                Some(if listed { ty.array() } else { ty })
            }
            _ => None,
        };
        if let Some(ty) = extension { return Ok(Some((ty.oid(),-1))); }
        // Unquoted `char` is read as `character`, so this one was quoted.
        let builtin = if name == "char" { Some(18) } else if plain { type_oid(name) } else { None };
        let found = match builtin {
            Some(id) => if array { array_of(id) } else { Some(id) },
            None => self.named(name).map(|(id,_)| id.saturating_add(u32::from(array))),
        };
        let Some(id) = found else { return Ok(None); };
        // `bit` alone has a length of 1, and `character` too.
        let mut modifier = None;
        if !t.modifiers.is_empty() || name == "character" {
            if builtin.is_none() {
                return Err(SqlError::new("42601",format!("type modifier is not allowed for type \"{}\"",name)));
            }
            let (ty,length) = bind::resolve_type(&t).map_err(|mut e| { e.position = None; e })?;
            modifier = Some(bind::typmod_of(ty.element().unwrap_or(ty),length));
        }
        Ok(Some((id,modifier.unwrap_or(-1))))
    }

    /// Why `s` isn't a value of the `reg*` type `id`.
    pub(super) fn unfound(&self,id: u32,s: &str) -> SqlError {
        if id == 2206 {
            return match self.type_expression(s) {
                Err(e) => e,
                Ok(_) => match sql::parse_type(s) {
                    Ok(t) => match t.name.split_once('.') {
                        Some((schema,_)) if self.space_id(schema).is_none() =>
                            SqlError::new("3F000",format!("schema \"{}\" does not exist",schema)),
                        _ => no_type(&t.name),
                    },
                    Err(_) => no_type(s),
                },
            };
        }
        // These name what was meant, without its quotes; functions keep them.
        let meant = || object(s).map_or_else(|| s.to_string(),|n| match n.schema {
            Some(schema) => format!("{}.{}",schema,n.name),
            None => n.name,
        });
        if id == 4191 {
            if object(s).is_none() { return SqlError::new("42602","invalid name syntax".to_string()); }
            return SqlError::new("42704",format!("collation \"{}\" for encoding \"UTF8\" does not exist",meant()));
        }
        let (code,what,name) = match id {
            4096 => ("42704","role",meant()), 2205 => ("42P01","relation",meant()),
            4089 => ("3F000","schema",meant()), 24 | 2202 => ("42883","function",s.to_string()),
            _ => return SqlError::new("22P02",format!("invalid input syntax for type oid: \"{}\"",s)),
        };
        SqlError::new(code,format!("{} \"{}\" does not exist",what,name))
    }
}
