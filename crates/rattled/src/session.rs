//! PostgreSQL session settings and diagnostic positions.

pub fn character_position(text: &str, offset: usize) -> u32 {
    let prefix = match text.get(..offset) {
        Some(prefix) => prefix,
        None => text,
    };
    prefix.chars().count().saturating_add(1).min(u32::MAX as usize) as u32
}

pub fn supports_encoding(value: &str) -> bool {
    value.eq_ignore_ascii_case("UTF8")
        || value.eq_ignore_ascii_case("UTF-8")
        || value.eq_ignore_ascii_case("UNICODE")
}

pub fn parameter_status<'a>(user: &'a str, application: &'a str) -> [(&'static str, &'a str); 13] {
    [
        ("application_name", application),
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
        assert!(!supports_encoding("LATIN1"));
        assert!(!supports_encoding(""));
    }

    #[test]
    fn reports_session_settings() {
        let settings = parameter_status("alice", "psql");
        assert!(settings.contains(&("application_name", "psql")));
        assert!(settings.contains(&("session_authorization", "alice")));
        assert!(settings.contains(&("server_version", engine::SERVER_VERSION)));
        assert!(settings.contains(&("client_encoding", "UTF8")));
    }
}
