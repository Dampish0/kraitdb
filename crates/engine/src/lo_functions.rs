//! The server's large object functions, which libpq calls by OID through
//! the FunctionCall message and SQL calls by name.
use super::*;
use crate::large_objects::{Frozen, Layout, Meta, Open, Source, LIMIT};
use types::Value;

type Res<T> = Result<T,SqlError>;

const INV_READ: i64 = 0x40000;
const INV_WRITE: i64 = 0x20000;

pub(super) fn is_function(name: &str) -> bool {
    matches!(name,"lo_creat"|"lo_create"|"lo_open"|"lo_close"|"loread"|"lowrite"|"lo_lseek"|"lo_lseek64"
        |"lo_tell"|"lo_tell64"|"lo_truncate"|"lo_truncate64"|"lo_unlink"|"lo_from_bytea"|"lo_get"|"lo_put"
        |"lo_import"|"lo_export")
}

pub(super) fn writes(name: &str) -> bool {
    matches!(name,"lo_creat"|"lo_create"|"lo_from_bytea"|"lo_put"|"lo_unlink"|"lowrite"|"lo_truncate"|"lo_truncate64")
}

/// The parameters and result of a call with `n` arguments.
pub(super) fn signature(name: &str, n: usize) -> Option<(Vec<Type>, Type)> {
    use Type::{Bytea, Int4, Int8, Text};
    // An OID is an int8 here.
    let oid = Int8;
    Some(match (name,n) {
        ("lo_creat",1) => (vec![Int4],oid),
        ("lo_create",1) => (vec![oid],oid),
        ("lo_open",2) => (vec![oid,Int4],Int4),
        ("lo_close"|"lo_tell",1) => (vec![Int4],Int4),
        ("loread",2) => (vec![Int4,Int4],Bytea),
        ("lowrite",2) => (vec![Int4,Bytea],Int4),
        ("lo_lseek",3) => (vec![Int4,Int4,Int4],Int4),
        ("lo_lseek64",3) => (vec![Int4,Int8,Int4],Int8),
        ("lo_tell64",1) => (vec![Int4],Int8),
        ("lo_truncate",2) => (vec![Int4,Int4],Int4),
        ("lo_truncate64",2) => (vec![Int4,Int8],Int4),
        ("lo_unlink",1) => (vec![oid],Int4),
        ("lo_from_bytea",2) => (vec![oid,Bytea],oid),
        ("lo_get",1) => (vec![oid],Bytea),
        ("lo_get",3) => (vec![oid,Int8,Int4],Bytea),
        // void
        ("lo_put",3) => (vec![oid,Int8,Bytea],Text),
        ("lo_import",1) => (vec![Text],oid),
        ("lo_import",2) => (vec![Text,oid],oid),
        ("lo_export",2) => (vec![oid,Text],Int4),
        _ => return None,
    })
}

fn integer(a: &[Value], i: usize) -> Res<i64> {
    match a.get(i) {
        Some(Value::Int2(n)) => Ok(i64::from(*n)),
        Some(Value::Int4(n)) => Ok(i64::from(*n)),
        Some(Value::Int8(n)) => Ok(*n),
        _ => Err(crate::large_objects::corrupt()),
    }
}

/// An OID argument, which a negative int4 wraps to as PostgreSQL's cast does.
fn object(a: &[Value], i: usize) -> Res<u32> {
    let n = integer(a,i)?;
    if n < i64::from(i32::MIN) || n > i64::from(u32::MAX) {
        return Err(SqlError::new("22003","OID out of range".to_string()));
    }
    Ok(n as u32)
}

fn bytes(a: &[Value], i: usize) -> Res<&[u8]> {
    match a.get(i) { Some(Value::Bytea(b)) => Ok(b), _ => Err(crate::large_objects::corrupt()) }
}

fn int4(n: u64) -> Res<Value> {
    i32::try_from(n).map(Value::Int4).map_err(|_| crate::large_objects::corrupt())
}

fn seek_target(n: i128) -> Res<u64> {
    u64::try_from(n).ok().filter(|&n| n <= LIMIT)
        .ok_or_else(|| SqlError::new("22023",format!("invalid large object seek target: {}",n)))
}

fn not_writable(fd: i64) -> SqlError {
    SqlError::new("55000",format!("large object descriptor {} was not opened for writing",fd))
}

impl Engine {
    pub(super) fn large_object_function(&self, name: &str, a: &[Value]) -> Res<Value> {
        if a.iter().any(|v| matches!(v,Value::Null)) { return Ok(Value::Null); }
        match name {
            "lo_creat" => {
                self.check_write("lo_creat()")?;
                Ok(Value::Int8(i64::from(self.large_create(0)?)))
            }
            "lo_create" => {
                self.check_write("lo_create()")?;
                Ok(Value::Int8(i64::from(self.large_create(object(a,0)?)?)))
            }
            "lo_from_bytea" => {
                self.check_write("lo_from_bytea()")?;
                let oid = self.large_create(object(a,0)?)?;
                let (l,_) = self.large_lookup(oid)?;
                self.large_write(l,oid,0,bytes(a,1)?)?;
                Ok(Value::Int8(i64::from(oid)))
            }
            "lo_unlink" => {
                self.check_write("lo_unlink()")?;
                let (l,m) = self.large_lookup(object(a,0)?)?;
                self.large_require_owner(&m)?;
                self.large_remove(l,&m)?;
                Ok(Value::Int4(1))
            }
            "lo_put" => {
                self.check_write("lo_put()")?;
                let (l,m) = self.large_lookup(object(a,0)?)?;
                self.large_require(&m,"update")?;
                self.large_write(l,m.oid,seek_target(i128::from(integer(a,1)?))?,bytes(a,2)?)?;
                Ok(Value::Text(String::new()))
            }
            "lo_get" => self.large_get(a),
            "lo_open" => self.large_open(object(a,0)?,integer(a,1)?),
            "lo_close" => {
                self.temporary.large.close(integer(a,0)?)?;
                Ok(Value::Int4(0))
            }
            "loread" => {
                let length = integer(a,1)?.max(0) as u64;
                let data = self.large_at(integer(a,0)?,|l,open,tx| {
                    let data = match &open.frozen {
                        Some(frozen) => frozen.read(tx,l,open.loid,open.offset,length)?,
                        None => {
                            let source = Source::Live(tx);
                            let end = crate::large_objects::size(source,l,open.loid)?;
                            crate::large_objects::read(source,l,open.loid,open.offset,length,end)?
                        }
                    };
                    open.offset += data.len() as u64;
                    Ok(data)
                })?;
                Ok(Value::Bytea(data))
            }
            "lowrite" => {
                self.check_write("lowrite()")?;
                let fd = integer(a,0)?;
                let data = bytes(a,1)?;
                let (loid,offset) = self.temporary.large.with(fd,|o| {
                    if !o.write { return Err(not_writable(fd)); }
                    Ok((o.loid,o.offset))
                })?;
                let (l,_) = self.large_lookup(loid)?;
                self.large_write(l,loid,offset,data)?;
                self.temporary.large.with(fd,|o| { o.offset = offset + data.len() as u64; Ok(()) })?;
                int4(data.len() as u64)
            }
            "lo_truncate" | "lo_truncate64" => {
                self.check_write(&format!("{}()",name))?;
                let fd = integer(a,0)?;
                let loid = self.temporary.large.with(fd,|o| {
                    if !o.write { return Err(not_writable(fd)); }
                    Ok(o.loid)
                })?;
                let n = integer(a,1)?;
                let length = u64::try_from(n).ok().filter(|&n| n <= LIMIT).ok_or_else(||
                    SqlError::new("22023",format!("invalid large object truncation target: {}",n)))?;
                let (l,_) = self.large_lookup(loid)?;
                self.large_resize(l,loid,length)?;
                Ok(Value::Int4(0))
            }
            "lo_lseek" | "lo_lseek64" => {
                let (fd,by,whence) = (integer(a,0)?,integer(a,1)?,integer(a,2)?);
                let at = self.large_at(fd,|l,open,tx| {
                    let base = match whence {
                        0 => 0,
                        1 => open.offset,
                        2 => match &open.frozen {
                            Some(frozen) => frozen.size(),
                            None => crate::large_objects::size(Source::Live(tx),l,open.loid)?,
                        },
                        _ => return Err(SqlError::new("22023",format!("invalid whence setting: {}",whence))),
                    };
                    open.offset = seek_target(i128::from(base) + i128::from(by))?;
                    Ok(open.offset)
                })?;
                if name == "lo_lseek64" { return Ok(Value::Int8(at as i64)); }
                int4(at).map_err(|_| SqlError::new("22003",format!("lo_lseek result out of range for large-object descriptor {}",fd)))
            }
            "lo_tell" | "lo_tell64" => {
                let fd = integer(a,0)?;
                let at = self.temporary.large.with(fd,|o| Ok(o.offset))?;
                if name == "lo_tell64" { return Ok(Value::Int8(at as i64)); }
                int4(at).map_err(|_| SqlError::new("22003",format!("lo_tell result out of range for large-object descriptor {}",fd)))
            }
            // Server files: refused, as COPY refuses them.
            "lo_import" | "lo_export" => {
                if !self.superuser() {
                    return Err(crate::roles::denied(format!("permission denied for function {}",name)));
                }
                Err(SqlError::new("0A000","server-side large object files are not supported yet".to_string()))
            }
            _ => Err(crate::large_objects::corrupt()),
        }
    }

    /// Runs `f` on an open descriptor and the storage it reads.
    fn large_at<T>(&self, fd: i64, f: impl FnOnce(Layout,&mut Open,&store::Txn) -> Res<T>) -> Res<T> {
        let layout = self.large_layout()?;
        let tx = self.tx()?;
        self.temporary.large.with(fd,|open| {
            let l = layout.ok_or_else(|| missing(open.loid))?;
            f(l,open,&tx)
        })
    }

    /// The object's storage and metadata, or 42704.
    pub(super) fn large_lookup(&self, oid: u32) -> Res<(Layout,Meta)> {
        let l = self.large_layout()?.ok_or_else(|| missing(oid))?;
        let m = crate::large_objects::meta(Source::Live(&*self.tx()?),l,oid)?.ok_or_else(|| missing(oid))?;
        Ok((l,m))
    }

    fn large_open(&self, oid: u32, mode: i64) -> Res<Value> {
        if mode & (INV_READ | INV_WRITE) == 0 {
            return Err(SqlError::new("22023",format!("invalid flags for opening a large object: {}",mode)));
        }
        let write = mode & INV_WRITE != 0;
        if write { self.check_write("lo_open(INV_WRITE)")?; }
        let (l,m) = self.large_lookup(oid)?;
        if mode & INV_READ != 0 { self.large_require(&m,"select")?; }
        if write { self.large_require(&m,"update")?; }
        let frozen = if write { None } else { Some(Frozen::new(&*self.tx()?,l,oid)?) };
        Ok(Value::Int4(self.temporary.large.open(oid,write,frozen)?))
    }

    fn large_get(&self, a: &[Value]) -> Res<Value> {
        let range = if a.len() == 3 {
            let (offset,length) = (integer(a,1)?,integer(a,2)?);
            if length < 0 { return Err(SqlError::new("22023","requested length cannot be negative".to_string())); }
            Some((offset,length as u64))
        } else { None };
        let (l,m) = self.large_lookup(object(a,0)?)?;
        self.large_require(&m,"select")?;
        let (offset,length) = match range {
            Some((offset,length)) => (seek_target(i128::from(offset))?,length),
            None => (0,u64::MAX),
        };
        let tx = self.tx()?;
        let source = Source::Live(&tx);
        let end = crate::large_objects::size(source,l,m.oid)?;
        Ok(Value::Bytea(crate::large_objects::read(source,l,m.oid,offset,length,end)?))
    }
}

impl Engine {
    /// What a FunctionCall of the function `oid` runs: a SELECT of it, which
    /// checks its privileges and is admitted like any other statement, and
    /// the types of its parameters.
    pub fn fastpath_target(&self, oid: u32) -> Res<(String, Vec<u32>)> {
        let refused = |name: &str| SqlError::new("0A000",format!("cannot call function \"{}\" via fastpath interface",name));
        let (schema,name,types) = if let Some(f) = self.objects.functions.get(&oid) {
            if f.procedure || f.set || f.language == "aggregate" { return Err(refused(&f.name)); }
            (self.space_name(f.schema).to_string(),f.name.clone(),crate::signature::inputs(&f.args))
        } else {
            let builtin = crate::metadata::PROCS.lines().find_map(|line| {
                let mut field = line.split('|');
                if field.next()?.parse::<u32>().ok()? != oid { return None; }
                let (name,args) = (field.next()?,field.next()?);
                let (kind,set) = (field.nth(1)?,field.nth(2)?);
                Some((name,args,kind == "f" && set == "f"))
            });
            let Some((name,args,plain)) = builtin else {
                return Err(SqlError::new("42883",format!("function with OID {} does not exist",oid)));
            };
            if !plain { return Err(refused(name)); }
            ("pg_catalog".to_string(),name.to_string(),args.split_whitespace().filter_map(|a| a.parse().ok()).collect())
        };
        let quoted = |s: &str| format!("\"{}\"",s.replace('"',"\"\""));
        let parameters = (1..=types.len()).map(|n| format!("${}",n)).collect::<Vec<_>>().join(",");
        Ok((format!("SELECT {}.{}({})",quoted(&schema),quoted(&name),parameters),types))
    }
}

pub(super) fn missing(oid: u32) -> SqlError {
    SqlError::new("42704",format!("large object {} does not exist",oid))
}
