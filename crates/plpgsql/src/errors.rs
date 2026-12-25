//! Match exact and class conditions. OTHERS excludes cancellation and ASSERT.
use super::*;
use parser::Cursor;
use run::Frame;

fn code(name: &str) -> &str {
    match name {
        "raise_exception" => "P0001", "no_data_found" => "P0002", "too_many_rows" => "P0003",
        "assert_failure" => "P0004", "plpgsql_error" => "P0000", "case_not_found" => "20000",
        "data_exception" => "22000", "null_value_not_allowed" => "22004", "error_in_assignment" => "22005",
        "integrity_constraint_violation" => "23000", "foreign_key_violation" => "23503", "check_violation" => "23514",
        "dependent_objects_still_exist" => "2BP01", "query_canceled" => "57014", "duplicate_function" => "42723",
        "duplicate_object" => "42710", "invalid_function_definition" => "42P13", "wrong_object_type" => "42809",
        "indeterminate_datatype" => "42P18", "duplicate_alias" => "42712", "ambiguous_parameter" => "42P08",
        "in_failed_sql_transaction" => "25P02", "invalid_transaction_state" => "25000", "active_sql_transaction" => "25001",
        "invalid_transaction_termination" => "2D000", "function_executed_no_return_statement" => "2F005",
        "io_error" => "58030", "data_corrupted" => "XX001", "index_corrupted" => "XX002",
        "invalid_sql_statement_name" => "26000", "invalid_cursor_name" => "34000", "invalid_cursor_state" => "24000",
        "invalid_prepared_statement_definition" => "42P14", "bad_copy_file_format" => "22P04",
        "duplicate_prepared_statement" => "42P05", "duplicate_cursor" => "42P03", "invalid_binary_representation" => "22P03",
        "invalid_name" => "42602", "invalid_column_definition" => "42611", "substring_error" => "22011",
        "cardinality_violation" => "21000", "invalid_regular_expression" => "2201B", "invalid_parameter_mode" => "42P13",
        "out_of_memory" => "53200", "admin_shutdown" => "57P01", "object_not_in_prerequisite_state" => "55000",
        "insufficient_privilege" => "42501", "read_only_sql_transaction" => "25006", "invalid_schema_definition" => "42P15",
        "invalid_catalog_name" => "3D000", "stacked_diagnostics_accessed_without_active_handler" => "0Z002",
        "invalid_object_definition" => "42P17", "invalid_savepoint_specification" => "3B001",
        "serialization_failure" => "40001", "transaction_resolution_unknown" => "08007",
        "no_data" => "02000", "too_many_connections" => "53300", "invalid_authorization_specification" => "28000",
        "invalid_password" => "28P01", "invalid_cursor_definition" => "42P11",
        // SQLSTATE names shared with the engine.
        "warning" => "01000",
        "no_active_sql_transaction" => "25P01",
        "feature_not_supported" => "0A000",
        "protocol_violation" => "08P01",
        "string_data_right_truncation" => "22001",
        "numeric_value_out_of_range" => "22003",
        "division_by_zero" => "22012",
        "character_not_in_repertoire" => "22021",
        "invalid_text_representation" => "22P02",
        "invalid_parameter_value" => "22023",
        "invalid_schema_name" => "3F000",
        "undefined_parameter" => "42P02",
        "invalid_row_count_in_limit_clause" => "2201W",
        "invalid_row_count_in_result_offset_clause" => "2201X",
        "not_null_violation" => "23502",
        "unique_violation" => "23505",
        "exclusion_violation" => "23P01",
        "syntax_error" => "42601",
        "undefined_column" => "42703",
        "undefined_table" => "42P01",
        "undefined_function" => "42883",
        "undefined_object" => "42704",
        "duplicate_table" => "42P07",
        "duplicate_column" => "42701",
        "ambiguous_column" => "42702",
        "ambiguous_function" => "42725",
        "datatype_mismatch" => "42804",
        "cannot_coerce" => "42846",
        "invalid_column_reference" => "42P10",
        "grouping_error" => "42803",
        "syntax_error_or_access_rule_violation" => "42000",
        "invalid_table_definition" => "42P16",
        "statement_too_complex" => "54001",
        "program_limit_exceeded" => "54000",
        "too_many_columns" => "54011",
        "invalid_escape_character" => "22019",
        "invalid_escape_sequence" => "22025",
        "invalid_argument_for_power_function" => "2201F",
        "invalid_argument_for_log" => "2201E",
        "internal_error" => "XX000",
        "successful_completion" => "00000",
        _ => name,
    }
}

pub fn matches(name: &str, state: &str) -> bool {
    if name == "others" { return !matches!(state, "57014" | "P0004"); }
    let c = code(name);
    c == state || c.ends_with("000") && c.get(..2) == state.get(..2)
}

impl<S: Spi> Frame<'_, S> {
    pub fn diagnostic(&self, key: &str) -> Result<String> {
        let e = self.stacked.as_ref().ok_or_else(|| err("0Z002", "GET STACKED DIAGNOSTICS cannot be used outside an exception handler"))?;
        Ok(match key {
            "returned_sqlstate" => e.state().to_string(),
            "message_text" => e.message.clone(),
            "schema_name" => e.object.as_ref().map(|o| o.schema.clone()).unwrap_or_default(),
            "table_name" => e.object.as_ref().map(|o| o.table.clone()).unwrap_or_default(),
            "constraint_name" => e.object.as_ref().map(|o| o.constraint.clone()).unwrap_or_default(),
            "column_name" => e.object.as_ref().map(|o| o.column.clone()).unwrap_or_default(),
            "pg_datatype_name" => e.object.as_ref().map(|o| o.datatype.clone()).unwrap_or_default(),
            "pg_exception_detail" => e.detail.clone().unwrap_or_default(),
            "pg_exception_hint" => e.hint.clone().unwrap_or_default(),
            "pg_exception_context" => e.context.clone().unwrap_or_default(),
            _ => String::new(),
        })
    }

    pub fn raise(&mut self, sql: &str) -> Result<()> {
        if sql.is_empty() {
            return Err(self.stacked.clone().unwrap_or_else(|| err("0Z002", "RAISE without parameters cannot be used outside an exception handler")));
        }
        let mut p = Cursor::new(sql)?;
        let level = match p.word(0) {
            "debug" => "DEBUG", "log" => "LOG", "info" => "INFO", "notice" => "NOTICE",
            "warning" => "WARNING", "exception" => "EXCEPTION", _ => "",
        };
        if !level.is_empty() { p.bump(); }
        let exception = level.is_empty() || level == "EXCEPTION";
        let mut e = err(if exception { "P0001" } else if level == "WARNING" { "01000" } else { "00000" }, "");
        if p.eat("sqlstate") { e.custom_code = Some(p.string()?); }
        else if matches!(p.kind(), sql::lexer::TokenKind::String(_)) {
            let fmt = p.string()?;
            let mut chars = fmt.chars().peekable();
            while let Some(c) = chars.next() {
                if c != '%' { e.message.push(c); }
                else if chars.peek() == Some(&'%') { chars.next(); e.message.push('%'); }
                else {
                    p.need(",")?;
                    let v = self.expr(&p.expr(&[",","using"])?)?;
                    e.message.push_str(self.spi.format(&v.value).as_deref().unwrap_or("<NULL>"));
                }
            }
        } else if p.word(0) != "using" {
            e.message = p.id()?;
            e.custom_code = Some(code(&e.message).to_string());
        }
        if p.eat("using") {
            loop {
                let key = p.id()?;
                p.eat(":");
                p.need("=")?;
                let v = self.expr(&p.expr(&[","])?)?;
                let s = self.spi.format(&v.value).ok_or_else(|| err("22004", "RAISE statement option cannot be null"))?;
                match key.as_str() {
                    "message" => e.message = s,
                    "errcode" => e.custom_code = Some(code(&s).to_string()),
                    "detail" => e.detail = Some(s),
                    "hint" => e.hint = Some(s),
                    "schema" => e.object_mut().schema = s,
                    "table" => e.object_mut().table = s,
                    "constraint" => e.object_mut().constraint = s,
                    "column" => e.object_mut().column = s,
                    "datatype" => e.object_mut().datatype = s,
                    _ => return Err(p.bad()),
                }
                if !p.eat(",") { break; }
            }
        }
        p.need("")?;
        if e.state().len() != 5 || !e.state().bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            return Err(err("42704", &format!("unrecognized exception condition \"{}\"", e.state())));
        }
        if e.message.is_empty() { e.message = e.state().to_string(); }
        if exception { return Err(e); }
        self.spi.notice(level, e);
        Ok(())
    }
}
