//! Server configuration read from environment variables.
//!
//! The database connection string comes from `DATABASE_URL`, or, when that is
//! unset, is built from `POSTGRES_USER`, `POSTGRES_PASSWORD` and `POSTGRES_DB`
//! for the Postgres container in the same pod (`design/deployment.md` "Image").

use std::{fmt, path::PathBuf};

/// Runtime settings for the server.
#[derive(Clone)]
pub struct Config {
    /// Postgres connection string. Contains a password, so it is never logged.
    pub database_url: String,
    /// The file of the storage that replaces Postgres (`DATA_FILE`, APP010). Required: a
    /// default could be a place that is lost with the container.
    pub data_file: PathBuf,
    /// Whether to trust the rightmost `X-Forwarded-For` entry as the client IP.
    /// Only enable this behind an ingress that sets the header.
    pub trust_proxy: bool,
}

/// Reasons the configuration could not be loaded.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// A required variable is unset or empty.
    Missing(&'static str),
    /// A variable still contains the `change-me` placeholder from `.env.example`.
    Placeholder(&'static str),
    /// A variable has a value that cannot be understood.
    Invalid(&'static str),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} must be set (see .env.example)"),
            Self::Placeholder(name) => write!(f, "{name} still contains a change-me placeholder"),
            Self::Invalid(name) => write!(f, "{name} has an invalid value"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Loads the configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Loads the configuration through `lookup`, which maps a variable name to its value.
    /// Separated from [`Config::from_env`] so it can be tested without touching the environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let database_url = database_url(&lookup)?;
        let data_file = required(&lookup, "DATA_FILE")?.into();
        let trust_proxy = optional_bool(&lookup, "TRUST_PROXY")?;
        Ok(Self {
            database_url,
            data_file,
            trust_proxy,
        })
    }
}

/// Redacts secrets so a `{:?}` in a log line cannot leak them.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &"<redacted>")
            .field("data_file", &self.data_file)
            .field("trust_proxy", &self.trust_proxy)
            .finish()
    }
}

/// Host and port of the Postgres container in the same pod, used when the URL is built
/// from the `POSTGRES_*` variables.
const POD_DATABASE_HOST: &str = "127.0.0.1:5432";

/// The variables the URL is built from when `DATABASE_URL` is unset, in the order they
/// are checked.
const POSTGRES_PARTS: [&str; 3] = ["POSTGRES_USER", "POSTGRES_PASSWORD", "POSTGRES_DB"];

/// Returns the database connection string.
///
/// A non-empty `DATABASE_URL` wins (an external database). Otherwise the URL is
/// `postgres://<user>:<password>@127.0.0.1:5432/<db>` from `POSTGRES_USER`,
/// `POSTGRES_PASSWORD` and `POSTGRES_DB`, each part percent-encoded. This replaces the
/// former `sh` wrapper of the image, so `exec ... bocka reset-password` gets the same URL.
///
/// Errors: when none of the three `POSTGRES_*` variables is set, `Missing("DATABASE_URL")`
/// (nothing configured at all); when only some are set, `Missing` names the first missing
/// one in the order user, password, database. A `change-me` placeholder in any variable
/// is `Placeholder(<that name>)`.
fn database_url(lookup: &impl Fn(&str) -> Option<String>) -> Result<String, ConfigError> {
    if is_set(lookup, "DATABASE_URL") || !POSTGRES_PARTS.iter().any(|n| is_set(lookup, n)) {
        return required(lookup, "DATABASE_URL");
    }
    let user = required(lookup, POSTGRES_PARTS[0])?;
    let password = required(lookup, POSTGRES_PARTS[1])?;
    let db = required(lookup, POSTGRES_PARTS[2])?;
    Ok(format!(
        "postgres://{}:{}@{POD_DATABASE_HOST}/{}",
        percent_encode(&user),
        percent_encode(&password),
        percent_encode(&db)
    ))
}

/// Whether `name` has a value that is not only whitespace.
fn is_set(lookup: &impl Fn(&str) -> Option<String>, name: &str) -> bool {
    lookup(name).is_some_and(|v| !v.trim().is_empty())
}

/// Percent-encodes every byte except the RFC 3986 unreserved characters
/// (`A-Z a-z 0-9 - . _ ~`), so the result is safe as a URL user name, password or path
/// segment whatever characters the value contains (`@`, `:`, `/`, `%`, `#`, non-ASCII).
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Returns the non-empty, non-placeholder value of `name`.
fn required(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &'static str,
) -> Result<String, ConfigError> {
    let value = lookup(name)
        .filter(|v| !v.trim().is_empty())
        .ok_or(ConfigError::Missing(name))?;
    if value.contains("change-me") {
        return Err(ConfigError::Placeholder(name));
    }
    Ok(value)
}

/// Parses an optional `true`/`false` variable; unset or empty means `false`.
fn optional_bool(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &'static str,
) -> Result<bool, ConfigError> {
    match lookup(name).map(|v| v.trim().to_ascii_lowercase()) {
        None => Ok(false),
        Some(v) if v.is_empty() || v == "false" => Ok(false),
        Some(v) if v == "true" => Ok(true),
        Some(_) => Err(ConfigError::Invalid(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `DATA_FILE` of the tests.
    const DATA_FILE: &str = "/data/bocka.redb";

    /// Looks names up in `pairs` alone.
    fn only(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    /// Looks names up in `pairs`, with a valid `DATA_FILE`, which every configuration needs.
    fn lookup_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let mut pairs = pairs.to_vec();
        pairs.push(("DATA_FILE", DATA_FILE));
        only(&pairs)
    }

    /// `DATA_FILE` is required (APP010-A5): without it nothing starts, also not with a
    /// place that would be lost with the container.
    #[test]
    fn rejects_a_missing_or_blank_data_file() {
        let url = ("DATABASE_URL", "postgres://todo:secret@127.0.0.1:5432/todo");
        let err = ConfigError::Missing("DATA_FILE");
        assert_eq!(Config::from_lookup(only(&[url])).unwrap_err(), err);
        for blank in ["", " ", "\t\n"] {
            let lookup = only(&[url, ("DATA_FILE", blank)]);
            assert_eq!(Config::from_lookup(lookup).unwrap_err(), err, "{blank:?}");
        }
        assert_eq!(err.to_string(), "DATA_FILE must be set (see .env.example)");
    }

    #[test]
    fn loads_the_data_file() {
        let config = Config::from_lookup(lookup_from(&PARTS)).unwrap();
        assert_eq!(config.data_file, PathBuf::from(DATA_FILE));
    }

    #[test]
    fn loads_database_url() {
        let url = "postgres://todo:secret@127.0.0.1:5432/todo";
        let config = Config::from_lookup(lookup_from(&[("DATABASE_URL", url)])).unwrap();
        assert_eq!(config.database_url, url);
    }

    #[test]
    fn rejects_missing_or_empty_database_url() {
        let err = ConfigError::Missing("DATABASE_URL");
        assert_eq!(Config::from_lookup(lookup_from(&[])).unwrap_err(), err);
        assert_eq!(
            Config::from_lookup(lookup_from(&[("DATABASE_URL", "  ")])).unwrap_err(),
            err
        );
    }

    #[test]
    fn rejects_placeholder_password() {
        let url = "postgres://todo:change-me-db-password@127.0.0.1:5432/todo";
        assert_eq!(
            Config::from_lookup(lookup_from(&[("DATABASE_URL", url)])).unwrap_err(),
            ConfigError::Placeholder("DATABASE_URL")
        );
    }

    #[test]
    fn debug_output_hides_secrets() {
        let url = "postgres://todo:secret@127.0.0.1:5432/todo";
        let config = Config::from_lookup(lookup_from(&[("DATABASE_URL", url)])).unwrap();
        assert!(!format!("{config:?}").contains("secret"));
    }

    #[test]
    fn trust_proxy_defaults_to_false_and_parses_true() {
        let url = "postgres://todo:secret@127.0.0.1:5432/todo";
        let base = Config::from_lookup(lookup_from(&[("DATABASE_URL", url)])).unwrap();
        assert!(!base.trust_proxy);
        for (raw, expected) in [
            ("true", true),
            (" TRUE ", true),
            ("false", false),
            ("", false),
        ] {
            let pairs = [("DATABASE_URL", url), ("TRUST_PROXY", raw)];
            let config = Config::from_lookup(lookup_from(&pairs)).unwrap();
            assert_eq!(config.trust_proxy, expected, "TRUST_PROXY={raw:?}");
        }
    }

    #[test]
    fn rejects_unparseable_trust_proxy() {
        let pairs = [
            ("DATABASE_URL", "postgres://todo:secret@127.0.0.1:5432/todo"),
            ("TRUST_PROXY", "yes"),
        ];
        assert_eq!(
            Config::from_lookup(lookup_from(&pairs)).unwrap_err(),
            ConfigError::Invalid("TRUST_PROXY")
        );
    }

    // ---- PB001: DATABASE_URL built from POSTGRES_* (design/deployment.md "Image") ----

    /// The three POSTGRES_* parts of a valid pod configuration.
    const PARTS: [(&str, &str); 3] = [
        ("POSTGRES_USER", "todo"),
        ("POSTGRES_PASSWORD", "s3cretPass"),
        ("POSTGRES_DB", "todo"),
    ];

    /// Parses `url` with sqlx's own Postgres URL parser, as the server will.
    fn parse_pg(url: &str) -> sqlx::postgres::PgConnectOptions {
        use std::str::FromStr;
        sqlx::postgres::PgConnectOptions::from_str(url)
            .unwrap_or_else(|e| panic!("sqlx cannot parse the built URL: {e}"))
    }

    /// Percent-decodes `s` (test-only, independent of the encoder under test).
    fn percent_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).expect("escape");
                out.push(u8::from_str_radix(hex, 16).expect("hex escape"));
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).expect("utf-8")
    }

    /// Asserts that `url` parses back (through sqlx) to exactly `user` and `db` on host
    /// 127.0.0.1 port 5432, and that its password decodes to `password`.
    fn assert_round_trip(url: &str, user: &str, password: &str, db: &str) {
        let parsed = parse_pg(url);
        assert_eq!(parsed.get_host(), "127.0.0.1", "host of {url:?}");
        assert_eq!(parsed.get_port(), 5432, "port of {url:?}");
        assert_eq!(parsed.get_username(), user, "user of {url:?}");
        assert_eq!(parsed.get_database(), Some(db), "db of {url:?}");
        // sqlx has no password getter (and its `to_url_lossy` panics on some user
        // names), so the password is decoded from the userinfo here.
        let userinfo = url
            .strip_prefix("postgres://")
            .and_then(|r| r.split_once("@127.0.0.1:5432/"))
            .map(|(u, _)| u)
            .expect("userinfo");
        let (_, raw_password) = userinfo.split_once(':').expect("user:password");
        assert_eq!(
            percent_decode(raw_password),
            password,
            "password of {url:?}"
        );
    }

    #[test]
    fn database_url_wins_over_postgres_parts() {
        let url = "postgres://ext:pw@db.example:6543/other";
        let mut pairs = PARTS.to_vec();
        pairs.push(("DATABASE_URL", url));
        let config = Config::from_lookup(lookup_from(&pairs)).unwrap();
        assert_eq!(config.database_url, url);
    }

    #[test]
    fn database_url_wins_even_when_postgres_parts_are_incomplete() {
        let url = "postgres://ext:pw@db.example:6543/other";
        let pairs = [("DATABASE_URL", url), ("POSTGRES_USER", "only-user")];
        let config = Config::from_lookup(lookup_from(&pairs)).unwrap();
        assert_eq!(config.database_url, url);
    }

    #[test]
    fn builds_url_from_postgres_parts_with_pod_host() {
        let config = Config::from_lookup(lookup_from(&PARTS)).unwrap();
        assert_eq!(
            config.database_url,
            "postgres://todo:s3cretPass@127.0.0.1:5432/todo"
        );
        assert_round_trip(&config.database_url, "todo", "s3cretPass", "todo");
    }

    #[test]
    fn blank_database_url_counts_as_unset() {
        for blank in ["", " ", "\t", "  \n"] {
            let mut pairs = PARTS.to_vec();
            pairs.push(("DATABASE_URL", blank));
            let config = Config::from_lookup(lookup_from(&pairs))
                .unwrap_or_else(|e| panic!("DATABASE_URL={blank:?}: {e:?}"));
            assert_eq!(
                config.database_url, "postgres://todo:s3cretPass@127.0.0.1:5432/todo",
                "DATABASE_URL={blank:?}"
            );
        }
    }

    #[test]
    fn nothing_set_is_missing_database_url() {
        assert_eq!(
            Config::from_lookup(lookup_from(&[])).unwrap_err(),
            ConfigError::Missing("DATABASE_URL")
        );
        // Blank values everywhere are the same as nothing set.
        let blanks = [
            ("DATABASE_URL", " "),
            ("POSTGRES_USER", ""),
            ("POSTGRES_PASSWORD", " "),
            ("POSTGRES_DB", "\t"),
        ];
        assert_eq!(
            Config::from_lookup(lookup_from(&blanks)).unwrap_err(),
            ConfigError::Missing("DATABASE_URL")
        );
    }

    #[test]
    fn each_missing_part_is_named() {
        // Drop one part (unset, then blank): the error names exactly that part.
        for (i, (name, _)) in PARTS.iter().enumerate() {
            let others: Vec<(&str, &str)> = PARTS
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, p)| *p)
                .collect();
            assert_eq!(
                Config::from_lookup(lookup_from(&others)).unwrap_err(),
                ConfigError::Missing(name),
                "{name} unset"
            );
            let mut blank = others.clone();
            blank.push((name, "   "));
            assert_eq!(
                Config::from_lookup(lookup_from(&blank)).unwrap_err(),
                ConfigError::Missing(name),
                "{name} blank"
            );
        }
    }

    #[test]
    fn several_missing_parts_name_the_first_in_order() {
        // Order: user, password, database.
        let cases: [(&[(&str, &str)], &str); 3] = [
            (&[("POSTGRES_DB", "todo")], "POSTGRES_USER"),
            (&[("POSTGRES_USER", "todo")], "POSTGRES_PASSWORD"),
            (&[("POSTGRES_PASSWORD", "pw")], "POSTGRES_USER"),
        ];
        for (pairs, expected) in cases {
            assert_eq!(
                Config::from_lookup(lookup_from(pairs)).unwrap_err(),
                ConfigError::Missing(expected),
                "{pairs:?}"
            );
        }
    }

    #[test]
    fn special_characters_are_percent_encoded_and_round_trip() {
        let specials = [
            "p@ss",
            "a:b",
            "a/b",
            "a?b",
            "a#b",
            "100%",
            "%41",
            "with space",
            "ünïcödé",
            "パスワード",
            "all@:/?#% ünï",
            "plus+amp&eq=semi;",
            "back\\slash'quote\"",
            "[brackets]",
        ];
        for value in specials {
            let pairs = [
                ("POSTGRES_USER", value),
                ("POSTGRES_PASSWORD", value),
                ("POSTGRES_DB", value),
            ];
            let config = Config::from_lookup(lookup_from(&pairs))
                .unwrap_or_else(|e| panic!("{value:?}: {e:?}"));
            let url = &config.database_url;
            // Only RFC 3986 unreserved characters and %XX escapes in the parts.
            let rest = url.strip_prefix("postgres://").expect("scheme").replacen(
                "@127.0.0.1:5432/",
                ":",
                1,
            );
            assert!(
                rest.chars()
                    .all(|c| c.is_ascii_alphanumeric()
                        || matches!(c, '-' | '.' | '_' | '~' | '%' | ':')),
                "unencoded character in {url:?}"
            );
            assert_eq!(url.matches('@').count(), 1, "{url:?}");
            assert!(url.contains("@127.0.0.1:5432/"), "{url:?}");
            assert_round_trip(url, value, value, value);
        }
    }

    #[test]
    fn unreserved_characters_stay_readable() {
        let pairs = [
            ("POSTGRES_USER", "A-z.0_9~"),
            ("POSTGRES_PASSWORD", "Ab1-._~"),
            ("POSTGRES_DB", "db_1"),
        ];
        let config = Config::from_lookup(lookup_from(&pairs)).unwrap();
        assert_eq!(
            config.database_url,
            "postgres://A-z.0_9~:Ab1-._~@127.0.0.1:5432/db_1"
        );
    }

    #[test]
    fn placeholder_in_any_postgres_part_is_refused() {
        for (i, (name, _)) in PARTS.iter().enumerate() {
            let mut pairs = PARTS.to_vec();
            pairs[i].1 = "change-me-db-password";
            assert_eq!(
                Config::from_lookup(lookup_from(&pairs)).unwrap_err(),
                ConfigError::Placeholder(name),
                "change-me in {name}"
            );
            pairs[i].1 = "prefix-change-me";
            assert_eq!(
                Config::from_lookup(lookup_from(&pairs)).unwrap_err(),
                ConfigError::Placeholder(name),
                "embedded change-me in {name}"
            );
        }
    }

    #[test]
    fn debug_output_hides_built_url_and_password() {
        let pairs = [
            ("POSTGRES_USER", "todo"),
            ("POSTGRES_PASSWORD", "Xq9TopSecretValue"),
            ("POSTGRES_DB", "todo"),
        ];
        let config = Config::from_lookup(lookup_from(&pairs)).unwrap();
        let debug = format!("{config:?}");
        assert!(!debug.contains("Xq9TopSecretValue"), "{debug}");
        assert!(!debug.contains("postgres://"), "{debug}");
        assert!(!debug.contains("127.0.0.1"), "{debug}");
        let pretty = format!("{config:#?}");
        assert!(!pretty.contains("Xq9TopSecretValue"), "{pretty}");
    }

    #[test]
    fn config_errors_do_not_contain_values() {
        let pairs = [
            ("POSTGRES_USER", "todo"),
            ("POSTGRES_PASSWORD", "change-me-Xq9Secret"),
            ("POSTGRES_DB", "todo"),
        ];
        let err = Config::from_lookup(lookup_from(&pairs)).unwrap_err();
        assert!(!err.to_string().contains("Xq9Secret"), "{err}");
        assert!(!format!("{err:?}").contains("Xq9Secret"), "{err:?}");
    }
}
