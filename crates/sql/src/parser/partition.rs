//! `PARTITION BY`, `PARTITION OF` and `ATTACH`, `DETACH PARTITION`.

use super::*;

impl<'a> Parser<'a> {
    /// `PARTITION BY {RANGE | LIST | HASH} (key, ...)`, if it comes next.
    pub(super) fn partition_by(&mut self) -> Result<Option<Box<PartitionBy>>, SqlError> {
        let position = self.start();
        if !self.eat_kw("partition") { return Ok(None); }
        self.expect_kw("by")?;
        let at = self.start();
        let word = self.label()?.to_ascii_lowercase();
        let strategy = match word.as_str() {
            "range" => Strategy::Range,
            "list" => Strategy::List,
            "hash" => Strategy::Hash,
            _ => return Err(SqlError::at("22023", format!("unrecognized partitioning strategy \"{}\"", word), at)),
        };
        self.expect(&TokenKind::LParen)?;
        let mut keys = Vec::new();
        loop {
            let at = self.start();
            keys.push((self.index_key()?.uncollated(),at));
            let at = self.start();
            if self.opclass()?.is_some() { return Err(unsupported("operator classes in a partition key", at)); }
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(Some(Box::new(PartitionBy { strategy, keys, position })))
    }

    /// `FOR VALUES ...` or `DEFAULT`.
    pub(super) fn partition_bound(&mut self) -> Result<PartitionBound, SqlError> {
        let first = self.start();
        if self.eat_kw("default") { return Ok(PartitionBound::Default(first)); }
        self.expect_kw("for")?;
        self.expect_kw("values")?;
        let first = self.start();
        if self.eat_kw("in") {
            return Ok(PartitionBound::List(self.bound_list()?, first));
        }
        if self.eat_kw("from") {
            let from = self.bound_ends()?;
            self.expect_kw("to")?;
            return Ok(PartitionBound::Range(from, self.bound_ends()?, first));
        }
        self.expect_kw("with")?;
        self.expect(&TokenKind::LParen)?;
        let (mut modulus, mut remainder) = (None, None);
        loop {
            let at = self.start();
            let name = self.label()?.to_ascii_lowercase();
            let slot = match name.as_str() {
                "modulus" => &mut modulus,
                "remainder" => &mut remainder,
                _ => return Err(SqlError::at(codes::SYNTAX_ERROR,
                    format!("unrecognized hash partition bound specification \"{}\"", name), at)),
            };
            if slot.is_some() {
                return Err(SqlError::at("42710", format!("{} for hash partition provided more than once", name), at));
            }
            *slot = Some(self.signed()?);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        let missing = |what: &str| SqlError::new(codes::SYNTAX_ERROR, format!("{} for hash partition must be specified", what));
        Ok(PartitionBound::Hash(modulus.ok_or_else(|| missing("modulus"))?, remainder.ok_or_else(|| missing("remainder"))?, first))
    }

    fn bound_list(&mut self) -> Result<Vec<Expr>, SqlError> {
        self.expect(&TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            list.push(self.expr()?);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(list)
    }

    fn bound_ends(&mut self) -> Result<Vec<RangeEnd>, SqlError> {
        self.expect(&TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            let at = self.start();
            list.push(if self.eat_kw("minvalue") { RangeEnd::Min(at) }
                else if self.eat_kw("maxvalue") { RangeEnd::Max(at) }
                else { RangeEnd::Value(self.expr()?) });
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(list)
    }

    /// The rest of `CREATE TABLE name PARTITION OF parent ...`.
    pub(super) fn partition_of(&mut self, name: QualifiedName, if_not_exists: bool) -> Result<CreateTable, SqlError> {
        self.expect_kw("partition")?;
        self.expect_kw("of")?;
        let parent = self.qualified_name()?;
        let mut table = CreateTable { name, if_not_exists, ..CreateTable::default() };
        if self.eat(&TokenKind::LParen) {
            self.untyped = true;
            let elements = self.table_elements(&mut table);
            self.untyped = false;
            elements?;
        }
        let bound = self.partition_bound()?;
        table.parent = Some(Box::new((parent, bound)));
        table.partition = self.partition_by()?;
        table.parameters = self.table_parameters()?;
        self.tablespace()?;
        Ok(table)
    }
}
