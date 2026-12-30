//! Server configuration read from environment variables.

use std::{
    fmt,
    path::{Path, PathBuf},
};

/// Runtime settings for the server.
#[derive(Debug, Clone)]
pub struct Config {
    /// The file with all data (`DATA_FILE`, APP010). Required: a default could be a place that
    /// is lost with the container.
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
    /// `DATA_FILE` is missing and the settings of a version with Postgres are there.
    OldVersion,
    /// `LOCAL_ONLY` is on, but this server has data.
    LocalWithData,
    /// A variable has a value that cannot be understood.
    Invalid(&'static str),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} must be set (see .env.example)"),
            Self::Placeholder(name) => write!(f, "{name} still contains a change-me placeholder"),
            Self::OldVersion => write!(
                f,
                "DATA_FILE must be set: this version of Bocka keeps its data in a file and no \
                 longer uses Postgres. To move your data, download a backup in the settings of \
                 the old version, and restore it in this one"
            ),
            Self::LocalWithData => write!(
                f,
                "LOCAL_ONLY is on, but this server has tasks, which would no longer be shown. To \
                 move them, turn it off, download a backup in the settings and remove DATA_FILE \
                 (and the settings of Postgres); then turn it on and restore the backup in the \
                 browser"
            ),
            Self::Invalid(name) => write!(f, "{name} has an invalid value"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// `LOCAL_ONLY=true` (APP010): the server only hands out the app, and the data of each visitor
/// is in their browser. It then needs no other setting, but refuses to start over data that it
/// would hide (APP010-A7): an existing `DATA_FILE`, or the settings of a version with Postgres.
pub fn is_local_only(lookup: impl Fn(&str) -> Option<String>) -> Result<bool, ConfigError> {
    if !optional_bool(&lookup, "LOCAL_ONLY")? {
        return Ok(false);
    }
    match lookup("DATA_FILE").filter(|file| !file.trim().is_empty()) {
        // Also when it can't be told whether it exists.
        Some(file) if !matches!(Path::new(&file).try_exists(), Ok(false)) => {
            Err(ConfigError::LocalWithData)
        }
        None if OLD_SETTINGS.iter().any(|name| is_set(&lookup, name)) => {
            Err(ConfigError::LocalWithData)
        }
        _ => Ok(true),
    }
}

impl Config {
    /// Loads the configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Loads the configuration through `lookup`, which maps a variable name to its value.
    /// Separated from [`Config::from_env`] so it can be tested without touching the environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let data_file = required(&lookup, "DATA_FILE")
            .map_err(|e| match e {
                // The configuration of a version that kept the data in Postgres.
                ConfigError::Missing(_) if OLD_SETTINGS.iter().any(|n| is_set(&lookup, n)) => {
                    ConfigError::OldVersion
                }
                e => e,
            })?
            .into();
        let trust_proxy = optional_bool(&lookup, "TRUST_PROXY")?;
        Ok(Self {
            data_file,
            trust_proxy,
        })
    }
}

/// Settings of the versions with Postgres.
const OLD_SETTINGS: [&str; 2] = ["DATABASE_URL", "POSTGRES_PASSWORD"];

/// Whether `name` has a value that is not only whitespace.
fn is_set(lookup: &impl Fn(&str) -> Option<String>, name: &str) -> bool {
    lookup(name).is_some_and(|v| !v.trim().is_empty())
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
        let err = ConfigError::Missing("DATA_FILE");
        assert_eq!(Config::from_lookup(only(&[])).unwrap_err(), err);
        for blank in ["", " ", "\t\n"] {
            // Blank settings of an older version are the same as none.
            let pairs = [
                ("DATA_FILE", blank),
                ("DATABASE_URL", blank),
                ("POSTGRES_PASSWORD", blank),
            ];
            let result = Config::from_lookup(only(&pairs));
            assert_eq!(result.unwrap_err(), err, "{blank:?}");
        }
        assert_eq!(err.to_string(), "DATA_FILE must be set (see .env.example)");
    }

    #[test]
    fn loads_the_data_file() {
        let config = Config::from_lookup(lookup_from(&[])).unwrap();
        assert_eq!(config.data_file, PathBuf::from(DATA_FILE));
    }

    /// The settings of a version with Postgres: with either of these two, a missing
    /// `DATA_FILE` is explained with the way to move the data, and no value is shown.
    const OLD: [(&str, &str); 2] = [
        (
            "DATABASE_URL",
            "postgres://todo:Xq9Secret@127.0.0.1:5432/todo",
        ),
        ("POSTGRES_PASSWORD", "Xq9Secret"),
    ];

    /// After an update without new settings the error says what to do (APP010-A5): starting
    /// empty would look like lost data and leave `/setup` open.
    #[test]
    fn settings_of_a_version_with_postgres_are_explained() {
        for pairs in [&OLD[..1], &OLD[1..], &OLD[..]] {
            for blank in [None, Some(""), Some(" ")] {
                let mut pairs = pairs.to_vec();
                pairs.extend(blank.map(|blank| ("DATA_FILE", blank)));
                let error = Config::from_lookup(only(&pairs)).unwrap_err();
                assert_eq!(error, ConfigError::OldVersion, "{pairs:?}");
                let text = error.to_string();
                assert_eq!(
                    text,
                    "DATA_FILE must be set: this version of Bocka keeps its data in a file \
                     and no longer uses Postgres. To move your data, download a backup in the \
                     settings of the old version, and restore it in this one"
                );
                assert!(!text.contains("Xq9Secret") && !text.contains("postgres://"));
                assert!(!format!("{error:?}").contains("Xq9Secret"));
            }
        }
        // The user name alone is not enough to tell.
        let user = only(&[("POSTGRES_USER", "todo"), ("POSTGRES_DB", "todo")]);
        let error = Config::from_lookup(user).unwrap_err();
        assert_eq!(error, ConfigError::Missing("DATA_FILE"));
    }

    /// With a `DATA_FILE` the old settings are ignored: they are neither used nor a reason not
    /// to start, and they don't get into the log.
    #[test]
    fn old_settings_next_to_a_data_file_are_ignored() {
        let config = Config::from_lookup(lookup_from(&OLD)).unwrap();
        assert_eq!(config.data_file, PathBuf::from(DATA_FILE));
        for debug in [format!("{config:?}"), format!("{config:#?}")] {
            assert!(!debug.contains("Xq9Secret"), "{debug}");
            assert!(!debug.contains("postgres"), "{debug}");
        }
    }

    #[test]
    fn rejects_a_placeholder() {
        for value in ["change-me", "/data/change-me.redb"] {
            let error = Config::from_lookup(only(&[("DATA_FILE", value)])).unwrap_err();
            assert_eq!(error, ConfigError::Placeholder("DATA_FILE"));
            // Also with old settings: the file is set, only wrongly.
            let pairs = [OLD[0], ("DATA_FILE", value)];
            let error = Config::from_lookup(only(&pairs)).unwrap_err();
            assert_eq!(error, ConfigError::Placeholder("DATA_FILE"));
            assert_eq!(
                error.to_string(),
                "DATA_FILE still contains a change-me placeholder"
            );
        }
    }

    #[test]
    fn trust_proxy_defaults_to_false_and_parses_true() {
        let base = Config::from_lookup(lookup_from(&[])).unwrap();
        assert!(!base.trust_proxy);
        for (raw, expected) in [
            ("true", true),
            (" TRUE ", true),
            ("false", false),
            ("", false),
        ] {
            let config = Config::from_lookup(lookup_from(&[("TRUST_PROXY", raw)])).unwrap();
            assert_eq!(config.trust_proxy, expected, "TRUST_PROXY={raw:?}");
        }
    }

    #[test]
    fn rejects_unparseable_trust_proxy() {
        assert_eq!(
            Config::from_lookup(lookup_from(&[("TRUST_PROXY", "yes")])).unwrap_err(),
            ConfigError::Invalid("TRUST_PROXY")
        );
    }

    /// `LOCAL_ONLY` is only on with `true` (APP010-A7).
    #[test]
    fn local_only_is_off_unless_it_says_true() {
        assert_eq!(is_local_only(only(&[])), Ok(false));
        for (raw, expected) in [
            ("true", true),
            (" TRUE\n", true),
            ("false", false),
            ("False", false),
            ("", false),
            (" ", false),
        ] {
            let result = is_local_only(only(&[("LOCAL_ONLY", raw)]));
            assert_eq!(result, Ok(expected), "{raw:?}");
        }
        // Off, neither the data nor old settings matter here.
        let pairs = [("DATA_FILE", env!("CARGO_MANIFEST_DIR")), OLD[0], OLD[1]];
        assert_eq!(is_local_only(only(&pairs)), Ok(false));
    }

    /// A misspelled value stops the start, instead of a guess which kind of instance was
    /// meant; the text names the setting but not the value.
    #[test]
    fn a_misspelled_local_only_is_refused() {
        for raw in [
            "ture",
            "yes",
            "1",
            "0",
            "on",
            "local",
            "true false",
            "\"true\"",
        ] {
            let error = is_local_only(only(&[("LOCAL_ONLY", raw)])).unwrap_err();
            assert_eq!(error, ConfigError::Invalid("LOCAL_ONLY"), "{raw:?}");
            assert_eq!(error.to_string(), "LOCAL_ONLY has an invalid value");
        }
    }

    /// The error for a server whose data would no longer be shown says what to do and has no
    /// value in it.
    fn assert_local_with_data(result: Result<bool, ConfigError>, values: &[&str]) {
        let error = result.unwrap_err();
        assert_eq!(error, ConfigError::LocalWithData, "{values:?}");
        let text = error.to_string();
        for part in ["LOCAL_ONLY", "backup", "DATA_FILE", "restore"] {
            assert!(text.contains(part), "no {part} in {text}");
        }
        for value in values {
            assert!(!text.contains(value) && !format!("{error:?}").contains(value));
        }
    }

    /// `LOCAL_ONLY` over existing data is refused (APP010-A7), also when it can't be told
    /// whether there is data; a `DATA_FILE` that doesn't exist, or a blank one, is no data.
    #[test]
    fn local_only_is_refused_over_existing_data() {
        let local = ("LOCAL_ONLY", "true");
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let under_a_file = format!("{file}/bocka.redb");
        for there in [file, env!("CARGO_MANIFEST_DIR"), &under_a_file, "/data\0/x"] {
            let result = is_local_only(only(&[local, ("DATA_FILE", there)]));
            assert_local_with_data(result, &[there]);
        }
        let missing = concat!(env!("CARGO_MANIFEST_DIR"), "/target/no-such-file.redb");
        for none in [missing, "", " \n"] {
            let result = is_local_only(only(&[local, ("DATA_FILE", none)]));
            assert_eq!(result, Ok(true), "{none:?}");
        }
    }

    /// The settings of a version with Postgres are data too, unless there is a `DATA_FILE`:
    /// then they are left over.
    #[test]
    fn local_only_is_refused_with_the_settings_of_postgres() {
        let local = ("LOCAL_ONLY", "true");
        let secrets = ["Xq9Secret", "postgres://"];
        for old in OLD {
            assert_local_with_data(is_local_only(only(&[local, old])), &secrets);
            let result = is_local_only(only(&[local, old, ("DATA_FILE", " ")]));
            assert_local_with_data(result, &secrets);
            let missing = concat!(env!("CARGO_MANIFEST_DIR"), "/target/no-such-file.redb");
            let result = is_local_only(only(&[local, old, ("DATA_FILE", missing)]));
            assert_eq!(result, Ok(true));
            let blank = is_local_only(only(&[local, (old.0, " ")]));
            assert_eq!(blank, Ok(true));
        }
    }
}
