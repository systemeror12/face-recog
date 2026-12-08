//! Runtime configuration read from the process environment and an optional
//! `.env` file.
//!
//! Process environment variables always win over `.env` values. The `.env`
//! file is parsed leniently: lines that fail to parse are skipped so a stray
//! non-FaceRecog entry never blocks startup. Nothing here mutates the process
//! environment.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

/// Default listen address when `BIND_ADDR` is unset.
pub const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";
/// Default location of the built SPA when `WEB_DIST_DIR` is unset.
pub const DEFAULT_WEB_DIST_DIR: &str = "web/dist";
/// Default PostgreSQL pool size when `DATABASE_MAX_CONNECTIONS` is unset.
pub const DEFAULT_DATABASE_MAX_CONNECTIONS: u32 = 10;
/// Default ONNX model weights directory when `MODELS_DIR` is unset
/// (ADR 0003). Relative paths resolve against the working directory.
pub const DEFAULT_MODELS_DIR: &str = "models";

/// Errors raised while reading configuration. Messages name the variable but
/// never echo its value, so connection strings stay out of logs.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("missing required environment variable {0}")]
    Missing(&'static str),
    #[error("invalid value for environment variable {key}: {reason}")]
    Invalid { key: &'static str, reason: String },
}

/// Server configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// PostgreSQL + `pgvector` connection string.
    pub database_url: String,
    /// Maximum pooled PostgreSQL connections.
    pub database_max_connections: u32,
    /// Socket address the HTTP server listens on.
    pub bind_addr: SocketAddr,
    /// Directory holding the built SPA (`index.html` plus assets).
    pub web_dist_dir: PathBuf,
    /// Whether `serve` applies pending `sqlx` migrations at startup.
    pub run_migrations: bool,
    /// Whether session cookies carry `Secure`. Defaults to `true`; set
    /// `COOKIE_SECURE=false` only for local plain-HTTP development.
    pub cookie_secure: bool,
    /// Directory holding the verified ONNX model weights that
    /// `facerecog models download` fetches (ADR 0003).
    pub models_dir: PathBuf,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &"<redacted>")
            .field("database_max_connections", &self.database_max_connections)
            .field("bind_addr", &self.bind_addr)
            .field("web_dist_dir", &self.web_dist_dir)
            .field("run_migrations", &self.run_migrations)
            .field("cookie_secure", &self.cookie_secure)
            .field("models_dir", &self.models_dir)
            .finish()
    }
}

impl Config {
    /// Reads configuration from the process environment, falling back to
    /// `.env` in the current directory or its parents.
    pub fn from_env() -> Result<Self, ConfigError> {
        let env = EnvSource::load();
        Self::from_lookup(|key| env.get(key))
    }

    /// Reads configuration through an arbitrary key lookup (used by tests).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let get = |key: &str| lookup(key).filter(|value| !value.trim().is_empty());

        let database_url = get("DATABASE_URL").ok_or(ConfigError::Missing("DATABASE_URL"))?;

        let database_max_connections = match get("DATABASE_MAX_CONNECTIONS") {
            None => DEFAULT_DATABASE_MAX_CONNECTIONS,
            Some(raw) => match raw.trim().parse::<u32>() {
                Ok(n) if n > 0 => n,
                _ => {
                    return Err(ConfigError::Invalid {
                        key: "DATABASE_MAX_CONNECTIONS",
                        reason: "expected a positive integer".into(),
                    });
                }
            },
        };

        let bind_addr = get("BIND_ADDR")
            .unwrap_or_else(|| DEFAULT_BIND_ADDR.into())
            .trim()
            .parse::<SocketAddr>()
            .map_err(|err| ConfigError::Invalid {
                key: "BIND_ADDR",
                reason: err.to_string(),
            })?;

        let web_dist_dir =
            PathBuf::from(get("WEB_DIST_DIR").unwrap_or_else(|| DEFAULT_WEB_DIST_DIR.into()));

        let run_migrations = match get("RUN_MIGRATIONS") {
            None => true,
            Some(raw) => parse_bool(&raw).ok_or_else(|| ConfigError::Invalid {
                key: "RUN_MIGRATIONS",
                reason: "expected true or false".into(),
            })?,
        };

        let cookie_secure = match get("COOKIE_SECURE") {
            None => true,
            Some(raw) => parse_bool(&raw).ok_or_else(|| ConfigError::Invalid {
                key: "COOKIE_SECURE",
                reason: "expected true or false".into(),
            })?,
        };

        let models_dir = models_dir_from_lookup(&lookup);

        Ok(Self {
            database_url,
            database_max_connections,
            bind_addr,
            web_dist_dir,
            run_migrations,
            cookie_secure,
            models_dir,
        })
    }
}

/// Reads `MODELS_DIR`, else [`DEFAULT_MODELS_DIR`].
///
/// Unlike [`Config::from_lookup`], this needs no `DATABASE_URL`, so
/// `facerecog models download` runs before PostgreSQL exists.
pub fn models_dir_from_lookup(lookup: impl Fn(&str) -> Option<String>) -> PathBuf {
    PathBuf::from(
        lookup("MODELS_DIR")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_MODELS_DIR.into()),
    )
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Process environment layered over an optional `.env` file.
#[derive(Debug, Default, Clone)]
pub struct EnvSource {
    dotenv: HashMap<String, String>,
}

impl EnvSource {
    /// Loads `.env` from the current directory or its parents, if present.
    pub fn load() -> Self {
        let mut dotenv = HashMap::new();
        if let Ok(iter) = dotenvy::dotenv_iter() {
            for (key, value) in iter.flatten() {
                dotenv.insert(key, value);
            }
        }
        Self { dotenv }
    }

    /// Returns the process environment value for `key`, else the `.env` value.
    pub fn get(&self, key: &str) -> Option<String> {
        std::env::var(key)
            .ok()
            .or_else(|| self.dotenv.get(key).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn nfr_007_config_applies_defaults() {
        let config = Config::from_lookup(lookup(&[(
            "DATABASE_URL",
            "postgres://user@localhost/facerecog",
        )]))
        .unwrap();
        assert_eq!(config.bind_addr, DEFAULT_BIND_ADDR.parse().unwrap());
        assert_eq!(config.web_dist_dir, PathBuf::from(DEFAULT_WEB_DIST_DIR));
        assert_eq!(
            config.database_max_connections,
            DEFAULT_DATABASE_MAX_CONNECTIONS
        );
        assert!(config.run_migrations);
        assert!(config.cookie_secure);
        assert_eq!(config.models_dir, PathBuf::from(DEFAULT_MODELS_DIR));
    }

    #[test]
    fn nfr_001_config_cookie_secure_defaults_on_and_can_be_disabled() {
        let base = ("DATABASE_URL", "postgres://user@localhost/facerecog");
        let off = Config::from_lookup(lookup(&[base, ("COOKIE_SECURE", "false")])).unwrap();
        assert!(!off.cookie_secure);
        let err = Config::from_lookup(lookup(&[base, ("COOKIE_SECURE", "maybe")])).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::Invalid {
                key: "COOKIE_SECURE",
                ..
            }
        ));
    }

    #[test]
    fn nfr_007_config_reads_overrides() {
        let config = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://user@localhost/facerecog"),
            ("BIND_ADDR", "0.0.0.0:9000"),
            ("WEB_DIST_DIR", "/srv/web"),
            ("DATABASE_MAX_CONNECTIONS", "4"),
            ("RUN_MIGRATIONS", "false"),
            ("MODELS_DIR", "/srv/models"),
        ]))
        .unwrap();
        assert_eq!(config.models_dir, PathBuf::from("/srv/models"));
        assert_eq!(config.bind_addr, "0.0.0.0:9000".parse().unwrap());
        assert_eq!(config.web_dist_dir, PathBuf::from("/srv/web"));
        assert_eq!(config.database_max_connections, 4);
        assert!(!config.run_migrations);
    }

    #[test]
    fn nfr_007_models_dir_resolves_without_database_url() {
        assert_eq!(
            models_dir_from_lookup(lookup(&[])),
            PathBuf::from(DEFAULT_MODELS_DIR)
        );
        assert_eq!(
            models_dir_from_lookup(lookup(&[("MODELS_DIR", "  ")])),
            PathBuf::from(DEFAULT_MODELS_DIR)
        );
        assert_eq!(
            models_dir_from_lookup(lookup(&[("MODELS_DIR", "/srv/models")])),
            PathBuf::from("/srv/models")
        );
    }

    #[test]
    fn nfr_007_config_requires_database_url() {
        assert_eq!(
            Config::from_lookup(lookup(&[])),
            Err(ConfigError::Missing("DATABASE_URL"))
        );
    }

    #[test]
    fn nfr_007_config_rejects_invalid_values_without_echoing_them() {
        let err = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://user:secret@localhost/db"),
            ("BIND_ADDR", "not-an-address"),
        ]))
        .unwrap_err();
        assert!(matches!(
            err,
            ConfigError::Invalid {
                key: "BIND_ADDR",
                ..
            }
        ));

        let config = Config::from_lookup(lookup(&[(
            "DATABASE_URL",
            "postgres://user:secret@localhost/db",
        )]))
        .unwrap();
        assert!(!format!("{config:?}").contains("secret"));
    }
}
