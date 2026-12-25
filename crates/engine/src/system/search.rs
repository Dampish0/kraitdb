//! The text search catalogs: the built-in parser, templates, dictionaries and configurations,
//! with PostgreSQL's OIDs.

use super::*;

const PARSER: u32 = 3722;
const SIMPLE_TEMPLATE: u32 = 3727;
const SNOWBALL_TEMPLATE: u32 = 13260;
const OWNER: u32 = 10;
const CATALOG: u32 = 11;

/// Descriptions, as `\dF` and `\dFd` show them: the object's OID, its catalog's and the text.
const COMMENTS: [(u32, u32, &str); 9] = [
    (3727, 3764, "simple dictionary: just lower case and check for stopword"),
    (13260, 3764, "snowball stemmer"),
    (3748, 3602, "simple configuration"),
    (13274, 3602, "configuration for english language"),
    (3765, 3600, "simple dictionary: just lower case and check for stopword"),
    (13273, 3600, "snowball stemmer for english language"),
    (13278, 3602, "configuration for french language"),
    (13277, 3600, "snowball stemmer for french language"),
    (3722, 3601, "default word parser"),
];

/// The names of the functions behind the parser and the templates.
pub(super) fn function_name(oid: u32) -> Option<&'static str> {
    Some(match oid {
        3717 => "prsd_start",
        3718 => "prsd_nexttoken",
        3719 => "prsd_end",
        3720 => "prsd_headline",
        3721 => "prsd_lextype",
        3725 => "dsimple_init",
        3726 => "dsimple_lexize",
        13258 => "dsnowball_init",
        13259 => "dsnowball_lexize",
        _ => return None,
    })
}

/// The object, class, sub-object and text of the comment on each.
pub(super) fn comments() -> Vec<(u32, u32, u32, String)> {
    COMMENTS.iter().map(|c| (c.0, c.1, 0, c.2.to_string())).collect()
}

pub(super) fn rows(name: &str, rows: &mut Rows) {
    match name {
        "pg_ts_parser" => rows.push(&[
            ("oid", id(PARSER)), ("prsname", text("default")), ("prsnamespace", id(CATALOG)),
            ("prsstart", id(3717)), ("prstoken", id(3718)), ("prsend", id(3719)), ("prsheadline", id(3720)),
            ("prslextype", id(3721)),
        ]),
        "pg_ts_template" => for (oid, template, init, lexize) in
            [(SIMPLE_TEMPLATE, "simple", 3725, 3726), (SNOWBALL_TEMPLATE, "snowball", 13258, 13259)]
        {
            rows.push(&[("oid", id(oid)), ("tmplname", text(template)), ("tmplnamespace", id(CATALOG)),
                ("tmplinit", id(init)), ("tmpllexize", id(lexize))]);
        },
        "pg_ts_dict" => for dictionary in fts::Dictionary::ALL {
            let (template, options) = match dictionary {
                fts::Dictionary::Simple => (SIMPLE_TEMPLATE, N),
                fts::Dictionary::EnglishStem => (SNOWBALL_TEMPLATE, text("language = 'english', stopwords = 'english'")),
                fts::Dictionary::FrenchStem => (SNOWBALL_TEMPLATE, text("language = 'french', stopwords = 'french'")),
                // Its rows come with the extension.
                fts::Dictionary::Unaccent => continue,
            };
            rows.push(&[("oid", id(dictionary.oid())), ("dictname", text(dictionary.name())),
                ("dictnamespace", id(CATALOG)), ("dictowner", id(OWNER)), ("dicttemplate", id(template)),
                ("dictinitoption", options)]);
        },
        "pg_ts_config" => for config in fts::Config::ALL {
            rows.push(&[("oid", id(config.oid())), ("cfgname", text(config.name())), ("cfgnamespace", id(CATALOG)),
                ("cfgowner", id(OWNER)), ("cfgparser", id(PARSER))]);
        },
        "pg_ts_config_map" => for config in fts::Config::ALL {
            for (kind, _, _) in fts::parser::TOKEN_TYPES {
                let Some(dictionary) = config.chain(kind).dictionaries().next() else { continue };
                rows.push(&[("mapcfg", id(config.oid())), ("maptokentype", I(i32::from(kind))), ("mapseqno", I(1)),
                    ("mapdict", id(dictionary.oid()))]);
            }
        },
        _ => {}
    }
}
