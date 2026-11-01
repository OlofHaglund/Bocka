//! Server configuration read from environment variables.

use std::fmt;

/// Runtime settings for the server.
#[derive(Clone)]
pub struct Config {
    /// Postgres connection string. Contains a password, so it is never logged.
    pub database_url: String,
}

/// Reasons the configuration could not be loaded.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// A required variable is unset or empty.
    Missing(&'static str),
    /// A variable still contains the `change-me` placeholder from `.env.example`.
    Placeholder(&'static str),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} must be set (see .env.example)"),
            Self::Placeholder(name) => write!(f, "{name} still contains a change-me placeholder"),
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
        let database_url = required(&lookup, "DATABASE_URL")?;
        Ok(Self { database_url })
    }
}

/// Redacts secrets so a `{:?}` in a log line cannot leak them.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &"<redacted>")
            .finish()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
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
}
