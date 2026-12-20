use super::*;

fn offset(n: usize, i: i32) -> Option<usize> {
    let pos = if i < 0 { n.checked_sub(i.unsigned_abs() as usize)? } else { i as usize };
    if pos < n { Some(pos) } else { None }
}

fn subscript(s: &str) -> Option<i32> {
    s.trim_start_matches(|c: char| c.is_ascii_whitespace()).parse::<i32>().ok()
}

fn keys_error(v: &Jsonb, name: &str) -> SqlError {
    let kind = if matches!(v.v, Arr(_)) { "an array" } else { "a scalar" };
    invalid(&format!("cannot call {} on {}", name, kind))
}

impl Jsonb {
    /// -> text. Binary search by byte length, then unsigned UTF-8 bytes.
    pub fn field(&self, name: &str) -> Option<&Self> {
        if let Obj(o) = &self.v {
            let i = o.binary_search_by(|(k, _)| key_cmp(k, name)).ok()?;
            return o.get(i).map(|p| &p.1);
        }
        None
    }

    /// -> int. At the root PostgreSQL also indexes a wrapped scalar.
    pub fn element(&self, i: i32) -> Option<&Self> {
        match &self.v {
            Arr(a) => a.get(offset(a.len(), i)?),
            Obj(_) => None,
            _ if i == 0 || i == -1 => Some(self),
            _ => None,
        }
    }

    fn lookup(&self, path: &[&str], raw: bool) -> Option<&Self> {
        let mut v = self;
        for k in path {
            v = match &v.v {
                Obj(o) if raw => &o.iter().rev().find(|(name, _)| name == k)?.1,
                Obj(_) => v.field(k)?,
                Arr(_) => v.element(subscript(k)?)?,
                _ => return None,
            };
        }
        Some(v)
    }

    /// #>. Chain with and_then(Jsonb::text) for #>> or ->>.
    pub fn path(&self, path: &[&str]) -> Option<&Self> { self.lookup(path, false) }

    /// @>. Only the outermost array can directly contain a scalar RHS.
    /// For <@ reverse the operands.
    pub fn contains(&self, rhs: &Self) -> bool { self.covers(rhs, true) }

    fn covers(&self, rhs: &Self, root: bool) -> bool {
        match (&self.v, &rhs.v) {
            (Obj(_), Obj(o)) => o.iter().all(|(k, v)| {
                self.field(k).map(|x| x.covers(v, false)).unwrap_or(false)
            }),
            (Arr(a), Arr(b)) => b.iter().all(|v| a.iter().any(|x| x.covers(v, false))),
            (Arr(a), _) if root => a.iter().any(|x| x == rhs && !matches!(x.v, Obj(_) | Arr(_))),
            _ => self == rhs,
        }
    }

    /// ? sees only top-level keys and strings.
    pub fn exists(&self, key: &str) -> bool {
        match &self.v {
            Str(s) => s == key,
            Arr(a) => a.iter().any(|v| matches!(&v.v, Str(s) if s == key)),
            _ => self.field(key).is_some(),
        }
    }

    /// ?| with SQL NULL entries omitted.
    pub fn exists_any(&self, keys: &[&str]) -> bool { keys.iter().any(|k| self.exists(k)) }

    /// ?& with SQL NULL entries omitted.
    pub fn exists_all(&self, keys: &[&str]) -> bool { keys.iter().all(|k| self.exists(k)) }

    /// || merges two objects, otherwise concatenates two sequences.
    pub fn concat(&self, rhs: &Self) -> Res<Self> {
        if let (Obj(a), Obj(b)) = (&self.v, &rhs.v) {
            let mut fields = a.clone();
            fields.extend_from_slice(b);
            normalize(&mut fields);
            return Ok(node(Obj(fields)));
        }
        let mut out = Vec::new();
        for v in [self, rhs] {
            if let Arr(a) = &v.v { out.extend_from_slice(a); } else { out.push(v.clone()); }
        }
        node(Arr(out)).checked()
    }

    /// - text or text[]. Pass one name for the scalar overload.
    pub fn delete(&self, keys: &[&str]) -> Res<Self> {
        let mut result = self.clone();
        match &mut result.v {
            Obj(o) => o.retain(|(k, _)| !keys.contains(&k.as_str())),
            Arr(a) => a.retain(|v| !matches!(&v.v, Str(s) if keys.contains(&s.as_str()))),
            _ => return Err(invalid("cannot delete from scalar")),
        }
        Ok(result)
    }

    /// - int.
    pub fn delete_index(&self, index: i32) -> Res<Self> {
        let mut result = self.clone();
        match &mut result.v {
            Arr(a) => if let Some(i) = offset(a.len(), index) { a.remove(i); },
            Obj(_) => return Err(invalid("cannot delete from object using integer index")),
            _ => return Err(invalid("cannot delete from scalar")),
        }
        Ok(result)
    }

    /// jsonb_array_length.
    pub fn array_length(&self) -> Res<usize> {
        match &self.v {
            Arr(a) => Ok(a.len()),
            Obj(_) => Err(invalid("cannot get array length of a non-array")),
            _ => Err(invalid("cannot get array length of a scalar")),
        }
    }

    /// jsonb_strip_nulls removes object members recursively, retaining array positions.
    pub fn strip_nulls(&self) -> Self {
        match &self.v {
            Obj(o) => node(Obj(o.iter().filter(|(_, v)| !matches!(v.v, Null))
                .map(|(k, v)| (k.clone(), v.strip_nulls())).collect())),
            Arr(a) => node(Arr(a.iter().map(|v| v.strip_nulls()).collect())),
            _ => self.clone(),
        }
    }

    /// jsonb_each, borrowed to avoid copying large subtrees.
    pub fn each(&self) -> Res<&[(String, Jsonb)]> {
        match &self.v {
            Obj(o) => Ok(o.as_slice()),
            _ => Err(invalid("cannot call jsonb_each on a non-object")),
        }
    }

    /// jsonb_each_text.
    pub fn each_text(&self) -> Res<Vec<(String, Option<String>)>> {
        let pairs = self.each().map_err(|_| invalid("cannot call jsonb_each_text on a non-object"))?;
        Ok(pairs.iter().map(|(k, v)| (k.clone(), v.text())).collect())
    }

    /// jsonb_object_keys.
    pub fn object_keys(&self) -> Res<Vec<String>> {
        let pairs = self.each().map_err(|_| keys_error(self, "jsonb_object_keys"))?;
        Ok(pairs.iter().map(|(k, _)| k.clone()).collect())
    }

    /// jsonb_array_elements.
    pub fn elements(&self) -> Res<&[Jsonb]> {
        match &self.v {
            Arr(a) => Ok(a.as_slice()),
            Obj(_) => Err(invalid("cannot extract elements from an object")),
            _ => Err(invalid("cannot extract elements from a scalar")),
        }
    }

    /// jsonb_array_elements_text.
    pub fn elements_text(&self) -> Res<Vec<Option<String>>> {
        Ok(self.elements()?.iter().map(Jsonb::text).collect())
    }
}

impl Json {
    fn original(&self, v: &Jsonb) -> Self {
        let text = self.text.get(v.span.0..v.span.1).unwrap_or_default().to_string();
        Self { text, kind: v.kind() }
    }

    /// -> text. Duplicate fields resolve to the last occurrence.
    pub fn field(&self, name: &str) -> Res<Option<Self>> {
        if self.kind != "object" { return Ok(None); }
        self.path(&[name])
    }

    /// -> int, including negative subscripts.
    pub fn element(&self, i: i32) -> Res<Option<Self>> {
        if self.kind != "array" { return Ok(None); }
        Ok(self.tree()?.element(i).map(|v| self.original(v)))
    }

    /// #>. To implement ->> and #>>, apply text to the result.
    pub fn path(&self, path: &[&str]) -> Res<Option<Self>> {
        Ok(self.tree()?.lookup(path, true).map(|v| self.original(v)))
    }

    /// Unquote strings, return SQL NULL for JSON null.
    pub fn text(&self) -> Res<Option<String>> {
        match self.kind {
            "null" => Ok(None),
            "string" => Ok(self.tree()?.text()),
            _ => Ok(Some(self.text.clone())),
        }
    }

    /// json_array_length.
    pub fn array_length(&self) -> Res<usize> { self.tree()?.array_length() }

    /// json_each retains duplicates and source order.
    pub fn each(&self) -> Res<Vec<(String, Json)>> {
        match self.tree()?.v {
            Obj(o) => Ok(o.into_iter().map(|(k, v)| (k, self.original(&v))).collect()),
            Arr(_) => Err(invalid("cannot deconstruct an array as an object")),
            _ => Err(invalid("cannot deconstruct a scalar")),
        }
    }

    /// json_each_text.
    pub fn each_text(&self) -> Res<Vec<(String, Option<String>)>> {
        let mut rows = Vec::new();
        for (k, v) in self.each()? { rows.push((k, v.text()?)); }
        Ok(rows)
    }

    /// json_object_keys.
    pub fn object_keys(&self) -> Res<Vec<String>> {
        let tree = self.tree()?;
        if let Obj(o) = &tree.v { return Ok(o.iter().map(|(k, _)| k.clone()).collect()); }
        Err(keys_error(&tree, "json_object_keys"))
    }

    fn array(&self, name: &str) -> Res<Vec<Json>> {
        let tree = self.tree()?;
        if let Arr(a) = &tree.v { return Ok(a.iter().map(|v| self.original(v)).collect()); }
        let kind = if self.kind == "object" { "non-array" } else { "scalar" };
        Err(invalid(&format!("cannot call {} on a {}", name, kind)))
    }

    /// json_array_elements.
    pub fn elements(&self) -> Res<Vec<Json>> { self.array("json_array_elements") }

    /// json_array_elements_text.
    pub fn elements_text(&self) -> Res<Vec<Option<String>>> {
        let mut rows = Vec::new();
        for v in self.array("json_array_elements_text")? { rows.push(v.text()?); }
        Ok(rows)
    }
}

/// A missing intermediate component always leaves the target unchanged.
#[derive(Clone, Copy)]
enum Change<'a> {
    Delete,
    Set(&'a Jsonb, bool),
    Insert(&'a Jsonb, bool),
}

impl Jsonb {
    /// #-.
    pub fn delete_path(&self, path: &[Option<&str>]) -> Res<Self> {
        self.modify(path, Change::Delete)
    }

    /// jsonb_set. Only the last component may be created.
    pub fn set(&self, path: &[Option<&str>], value: &Self, create: bool) -> Res<Self> {
        self.modify(path, Change::Set(value, create))
    }

    /// jsonb_insert. The flag selects after instead of before for arrays.
    pub fn insert(&self, path: &[Option<&str>], value: &Self, after: bool) -> Res<Self> {
        self.modify(path, Change::Insert(value, after))
    }

    /// jsonb_set_lax. Supply "use_json_null" for the SQL default.
    pub fn set_lax(&self, path: &[Option<&str>], value: Option<&Self>, create: bool,
                   treatment: Option<&str>) -> Res<Self> {
        let bad = || invalid("null_value_treatment must be \"delete_key\", \"return_target\", \"use_json_null\", or \"raise_exception\"");
        let how = treatment.ok_or_else(bad)?;
        if let Some(v) = value { return self.set(path, v, create); }
        match how.to_ascii_lowercase().as_str() {
            "delete_key" => self.delete_path(path),
            "return_target" => Ok(self.clone()),
            "use_json_null" => self.set(path, &node(Null), create),
            "raise_exception" => Err(err("22004", "JSON value must not be null").with_detail(
                "Exception was raised because null_value_treatment is \"raise_exception\".".to_string())),
            _ => Err(bad()),
        }
    }

    fn modify(&self, path: &[Option<&str>], op: Change<'_>) -> Res<Self> {
        if !matches!(self.v, Arr(_) | Obj(_)) {
            return Err(invalid(if matches!(op, Change::Delete) {
                "cannot delete path in scalar"
            } else { "cannot set path in scalar" }));
        }
        if matches!(op, Change::Delete | Change::Set(_, false)) {
            if matches!(&self.v, Obj(o) if o.is_empty()) || matches!(&self.v, Arr(a) if a.is_empty()) {
                return Ok(self.clone());
            }
        }
        let mut result = self.clone();
        let mut current = &mut result;
        for (i, part) in path.iter().enumerate() {
            let last = i + 1 == path.len();
            let key = part.ok_or_else(|| SqlError::new("22004",
                format!("path element at position {} is null", i + 1)))?;
            match &mut current.v {
                Obj(o) => {
                    let pos = o.binary_search_by(|(k, _)| key_cmp(k, key));
                    if last {
                        match (pos, op) {
                            (Ok(j), Change::Delete) => { o.remove(j); }
                            (Ok(_), Change::Insert(_, _)) => return Err(invalid("cannot replace existing key")),
                            (Ok(j), Change::Set(v, _)) => {
                                if let Some(pair) = o.get_mut(j) { pair.1 = v.clone(); }
                            }
                            (Err(j), Change::Insert(v, _) | Change::Set(v, true)) => {
                                if key.contains('\0') { return Err(invalid("invalid object key")); }
                                o.insert(j, (key.to_string(), v.clone()));
                            }
                            _ => {}
                        }
                        break;
                    }
                    match pos.ok().and_then(|j| o.get_mut(j)) {
                        Some(pair) => current = &mut pair.1,
                        None => break,
                    }
                }
                Arr(a) => {
                    if a.is_empty() && matches!(op, Change::Delete | Change::Set(_, false)) { break; }
                    let sub = subscript(key).ok_or_else(|| SqlError::new("22P02",
                        format!("path element at position {} is not an integer: \"{}\"", i + 1, key)))?;
                    let pos = offset(a.len(), sub);
                    if last {
                        match (pos, op) {
                            (Some(j), Change::Delete) => { a.remove(j); }
                            (Some(j), Change::Set(v, _)) => {
                                if let Some(item) = a.get_mut(j) { *item = v.clone(); }
                            }
                            (Some(j), Change::Insert(v, after)) => a.insert(j + after as usize, v.clone()),
                            (None, Change::Insert(v, _) | Change::Set(v, true)) => {
                                if sub < 0 { a.insert(0, v.clone()); } else { a.push(v.clone()); }
                            }
                            _ => {}
                        }
                        break;
                    }
                    match pos.and_then(|j| a.get_mut(j)) {
                        Some(v) => current = v,
                        None => break,
                    }
                }
                _ => break,
            }
        }
        result.checked()
    }
}
