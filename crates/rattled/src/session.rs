//! PostgreSQL session settings and diagnostic positions.

pub fn character_position(text: &str, offset: usize) -> u32 {
    let prefix = match text.get(..offset) {
        Some(prefix) => prefix,
        None => text,
    };
    prefix.chars().count().saturating_add(1).min(u32::MAX as usize) as u32
}

/// Some statements are parsed without the semicolon that ends them, which is
/// where PostgreSQL places the error when they stop too early.
pub fn ended_early(message: &str, text: &str, position: Option<usize>) -> Option<&'static str> {
    let rest = text.get(position?..)?;
    if message == "syntax error at end of input" && rest.starts_with(';') { Some("syntax error at or near \";\"") } else { None }
}

pub fn supports_encoding(value: &str) -> bool {
    engine::encoding::Encoding::parse(value).is_some()
}

/// Apply the settings a client sends at login. They override those of the role and database and
/// become what RESET returns to. PostgreSQL applies `options` first, then the other parameters,
/// and refuses the login on any it cannot set. Protocol extensions start with `_pq_.`.
pub fn startup_settings(settings: &mut engine::Settings, params: &[(String, String)]) -> Result<(), (&'static str, String)> {
    let options = match params.iter().rev().find(|(name, _)| name == "options") {
        Some((_, text)) => wire::startup_options(text).map_err(|e| (e.code, e.message))?,
        None => Vec::new(),
    };
    let named = params.iter().filter(|(name, _)| {
        !matches!(name.as_str(), "user" | "database" | "replication" | "options") && !name.starts_with("_pq_.")
    });
    for (name, value) in options.iter().chain(named) {
        settings.set_default(name, value, false).map_err(|e| (e.code, e.message))?;
    }
    Ok(())
}

/// The settings reported at login, with the values used when the session has none of its own.
pub fn parameter_status<'a>(user: &'a str) -> [(&'static str, &'a str); 13] {
    [
        ("application_name", ""),
        ("client_encoding", "UTF8"),
        ("DateStyle", "ISO, MDY"),
        ("default_transaction_read_only", "off"),
        ("in_hot_standby", "off"),
        ("integer_datetimes", "on"),
        ("IntervalStyle", "postgres"),
        ("is_superuser", "on"),
        ("server_encoding", "UTF8"),
        ("server_version", engine::SERVER_VERSION),
        ("session_authorization", user),
        ("standard_conforming_strings", "on"),
        ("TimeZone", "UTC"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_semicolon_ends_a_statement_early() {
        let end = "syntax error at end of input";
        assert!(ended_early(end, "DO;", Some(2)).is_some());
        assert!(ended_early(end, "DO", Some(2)).is_none());
        assert!(ended_early(end, "DO", Some(9)).is_none());
        assert!(ended_early(end, "DO;", None).is_none());
        assert!(ended_early("other", "DO;", Some(2)).is_none());
    }

    #[test]
    fn positions_count_characters_from_one() {
        assert_eq!(character_position("", 0), 1);
        assert_eq!(character_position("aéz", 3), 3);
        assert_eq!(character_position("SELECT 'é' +", 13), 13);
    }

    #[test]
    fn invalid_offsets_point_to_end() {
        assert_eq!(character_position("aéz", 2), 4);
        assert_eq!(character_position("aéz", usize::MAX), 4);
    }

    #[test]
    fn client_encoding_aliases() {
        assert!(supports_encoding("Utf8"));
        assert!(supports_encoding("utf-8"));
        assert!(supports_encoding("UnICode"));
        assert!(supports_encoding("iso_8859_1"));
        assert!(supports_encoding("SQL_ASCII"));
        assert!(!supports_encoding("LATIN2"));
        assert!(!supports_encoding(""));
    }

    #[test]
    fn startup_settings_override_options() {
        let param = |name: &str, value: &str| (name.to_string(), value.to_string());
        let mut settings = engine::Settings::new("");
        let params = [param("user", "alice"), param("application_name", "psql"), param("_pq_.x", "1"),
            param("options", "-c application_name=lost --search-path=a -c default_transaction_isolation=serializable")];
        assert!(startup_settings(&mut settings, &params) == Ok(()));
        assert!(settings.application_name() == "psql");
        assert!(settings.value("search_path") == Some("a"));
        assert!(settings.value("default_transaction_isolation") == Some("serializable"));
        for (name, value, code) in [("nosuch", "1", "42704"), ("options", "-x", "42601"), ("lock_timeout", "x", "22023")] {
            assert!(startup_settings(&mut settings, &[param(name, value)]).map_err(|(code, _)| code) == Err(code));
        }
    }

    #[test]
    fn reports_session_settings() {
        let settings = parameter_status("alice");
        assert!(settings.contains(&("session_authorization", "alice")));
        assert!(settings.contains(&("server_version", engine::SERVER_VERSION)));
        assert!(settings.contains(&("client_encoding", "UTF8")));
    }
}
