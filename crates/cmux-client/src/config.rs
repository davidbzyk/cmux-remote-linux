//! Settings and launch options: the Linux stand-in for the Swift app's `@AppStorage` keys
//! (`cmux.host`, `cmux.port`, `cmux.demoMode`, `cmux.localNotificationsEnabled`) and its
//! environment and launch-argument overrides.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The relay port used when nothing else sets one.
pub const DEFAULT_PORT: u16 = cmux_proto::DEFAULT_PORT;

/// The saved settings, in `$XDG_CONFIG_HOME/cmux-remote/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// The Mac's Tailscale address; empty when not set.
    pub host: String,
    /// The relay port; 0 means the default, as an unset `UserDefaults` integer does.
    pub port: u16,
    /// Start in demo mode.
    pub demo_mode: bool,
    /// Raise desktop notifications for new inbox records.
    pub local_notifications_enabled: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 0,
            demo_mode: false,
            local_notifications_enabled: true,
        }
    }
}

/// Saving the settings failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("could not save the settings: {0}")]
pub struct ConfigError(pub String);

impl AppConfig {
    /// `$XDG_CONFIG_HOME/cmux-remote/config.toml`, or `~/.config/cmux-remote/config.toml`.
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("cmux-remote").join("config.toml"))
    }

    /// Reads the settings. A missing or unreadable file gives the defaults, as a fresh
    /// `UserDefaults` does.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the settings, replacing the file in one step.
    ///
    /// # Errors
    ///
    /// Fails when the directory or file cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let text = toml::to_string(self).map_err(|e| ConfigError(e.to_string()))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ConfigError(e.kind().to_string()))?;
        }
        let temporary = path.with_extension("toml.tmp");
        std::fs::write(&temporary, text).map_err(|e| ConfigError(e.kind().to_string()))?;
        std::fs::rename(&temporary, path).map_err(|e| ConfigError(e.kind().to_string()))
    }
}

/// What one bootstrap uses, resolved from the settings, the environment and the arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppOptions {
    /// The relay host; empty when not configured.
    pub host: String,
    /// The relay port.
    pub port: u16,
    /// Run on the demo dispatch instead of a relay.
    pub demo: bool,
    /// Raise desktop notifications.
    pub local_notifications_enabled: bool,
}

impl AppOptions {
    /// Resolves options the way `bootstrapOnce` does:
    ///
    /// - host: `CMUX_HOST` when non-empty, else the saved host;
    /// - port: `CMUX_PORT` when it is a valid port above 0, else the saved port, else 4399;
    /// - demo: the saved demo flag or `--demo`, or the fake relay (`CMUX_FAKE_RELAY=1` or
    ///   `--cmux-fake-relay`) unless `CMUX_REAL_RELAY=1` or `--cmux-real-relay` opts out.
    pub fn resolve(
        config: &AppConfig,
        env: impl Fn(&str) -> Option<String>,
        args: &[String],
    ) -> Self {
        let has_arg = |name: &str| args.iter().any(|arg| arg == name);
        let env_is_one = |name: &str| env(name).as_deref() == Some("1");
        let host = env("CMUX_HOST")
            .filter(|host| !host.is_empty())
            .unwrap_or_else(|| config.host.clone());
        let env_port = env("CMUX_PORT")
            .and_then(|value| value.parse::<i64>().ok())
            .and_then(|value| u16::try_from(value).ok())
            .filter(|port| *port > 0);
        let port = env_port.unwrap_or(if config.port == 0 {
            DEFAULT_PORT
        } else {
            config.port
        });
        let real_relay = env_is_one("CMUX_REAL_RELAY") || has_arg("--cmux-real-relay");
        let fake_relay =
            !real_relay && (env_is_one("CMUX_FAKE_RELAY") || has_arg("--cmux-fake-relay"));
        Self {
            host,
            port,
            demo: config.demo_mode || has_arg("--demo") || fake_relay,
            local_notifications_enabled: config.local_notifications_enabled,
        }
    }

    /// [`resolve`](Self::resolve) with this process's environment and arguments.
    pub fn from_process(config: &AppConfig) -> Self {
        let args: Vec<String> = std::env::args().collect();
        Self::resolve(config, |name| std::env::var(name).ok(), &args)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn resolve(config: &AppConfig, env: &[(&str, &str)], args: &[&str]) -> AppOptions {
        let env: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        AppOptions::resolve(config, |name| env.get(name).cloned(), &args)
    }

    fn saved(host: &str, port: u16) -> AppConfig {
        AppConfig {
            host: host.into(),
            port,
            ..AppConfig::default()
        }
    }

    #[test]
    fn environment_beats_saved_settings() {
        let options = resolve(
            &saved("my-mac.example.ts.net", 5000),
            &[("CMUX_HOST", "100.64.0.9"), ("CMUX_PORT", "4400")],
            &[],
        );
        assert_eq!(options.host, "100.64.0.9");
        assert_eq!(options.port, 4400);
    }

    #[test]
    fn empty_or_invalid_environment_falls_back() {
        let config = saved("my-mac.example.ts.net", 5000);
        for port in ["", "0", "-1", "abc", " 4400", "70000"] {
            let options = resolve(&config, &[("CMUX_HOST", ""), ("CMUX_PORT", port)], &[]);
            assert_eq!(options.host, "my-mac.example.ts.net");
            assert_eq!(options.port, 5000, "CMUX_PORT={port:?}");
        }
        assert_eq!(resolve(&saved("", 0), &[], &[]).port, 4399);
        assert_eq!(
            resolve(&saved("", 0), &[("CMUX_PORT", "+4401")], &[]).port,
            4401
        );
    }

    #[test]
    fn demo_comes_from_settings_flag_or_fake_relay() {
        let config = AppConfig::default();
        assert!(!resolve(&config, &[], &[]).demo);
        assert!(resolve(&config, &[], &["cmux-remote", "--demo"]).demo);
        assert!(resolve(&config, &[("CMUX_FAKE_RELAY", "1")], &[]).demo);
        assert!(resolve(&config, &[], &["--cmux-fake-relay"]).demo);
        assert!(
            !resolve(
                &config,
                &[("CMUX_FAKE_RELAY", "1"), ("CMUX_REAL_RELAY", "1")],
                &[]
            )
            .demo
        );
        assert!(!resolve(&config, &[], &["--cmux-fake-relay", "--cmux-real-relay"]).demo);
        let demo_saved = AppConfig {
            demo_mode: true,
            ..AppConfig::default()
        };
        assert!(resolve(&demo_saved, &[("CMUX_REAL_RELAY", "1")], &[]).demo);
    }

    #[test]
    fn settings_round_trip_and_bad_files_give_defaults() {
        let dir = std::env::temp_dir().join(format!("cmux-config-{}", uuid::Uuid::new_v4()));
        let path = dir.join("nested").join("config.toml");
        assert_eq!(AppConfig::load(&path), AppConfig::default());

        let config = AppConfig {
            host: "my-mac.example.ts.net".into(),
            port: 4400,
            demo_mode: true,
            local_notifications_enabled: false,
        };
        config.save(&path).unwrap();
        assert_eq!(AppConfig::load(&path), config);

        std::fs::write(&path, "port = \"not a number\"").unwrap();
        assert_eq!(AppConfig::load(&path), AppConfig::default());
        std::fs::write(&path, "host = \"my-mac\"").unwrap();
        assert_eq!(AppConfig::load(&path), saved("my-mac", 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
