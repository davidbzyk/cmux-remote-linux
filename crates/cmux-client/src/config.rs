//! Settings and launch options: the Linux stand-in for the Swift app's `@AppStorage` keys
//! (`cmux.host`, `cmux.port`, `cmux.demoMode`, `cmux.localNotificationsEnabled`) and its
//! environment and launch-argument overrides.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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

/// Reading or saving the settings failed. The texts name the problem, for a banner.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// The file exists but could not be read.
    #[error("could not read the settings file: {0}")]
    Read(String),
    /// The file is not valid settings TOML. Defaults are used, and the next save moves the
    /// file to `config.toml.bad` (or `config.toml.bad.1`, `.bad.2`… when that name is taken)
    /// instead of overwriting it.
    #[error("the settings file is not valid (defaults are in use): {0}")]
    Parse(String),
    /// Writing failed.
    #[error("could not save the settings: {0}")]
    Save(String),
}

impl AppConfig {
    /// `$XDG_CONFIG_HOME/cmux-remote/config.toml`, or `~/.config/cmux-remote/config.toml`.
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("cmux-remote").join("config.toml"))
    }

    /// Reads the settings. A missing file gives the defaults, as a fresh `UserDefaults` does.
    ///
    /// # Errors
    ///
    /// A file that exists but cannot be read or parsed is an error, so the UI can say so
    /// while it runs on [`AppConfig::default`]; the file is left as it is.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| {
                let place = match e.span() {
                    Some(span) => {
                        let (line, column) = position(&text, span.start);
                        format!("line {line}, column {column}: ")
                    }
                    None => String::new(),
                };
                ConfigError::Parse(format!(
                    "{}: {place}{}",
                    path.display(),
                    e.message().trim_end()
                ))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(ConfigError::Read(format!("{}: {e}", path.display()))),
        }
    }

    /// Writes the settings, replacing the file in one step. An existing file that cannot be
    /// loaded is first renamed to the first free name of `config.toml.bad`,
    /// `config.toml.bad.1`, `config.toml.bad.2`…, so a save never destroys settings the user
    /// may want to fix by hand, including an earlier bad copy. Returns where that file went.
    ///
    /// # Errors
    ///
    /// Fails when the directory or file cannot be written.
    pub fn save(&self, path: &Path) -> Result<Option<PathBuf>, ConfigError> {
        let failed = |e: std::io::Error| ConfigError::Save(format!("{}: {e}", path.display()));
        let text = toml::to_string(self).map_err(|e| ConfigError::Save(e.to_string()))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
        let mut moved = None;
        if path.exists() && Self::load(path).is_err() {
            let backup = free_backup_name(path)?;
            std::fs::rename(path, &backup).map_err(failed)?;
            let name = backup.file_name().unwrap_or_default().to_string_lossy();
            log::warn!("settings: moved an unreadable settings file aside to {name}");
            moved = Some(backup);
        }
        let temporary = temporary_path(path);
        let written =
            std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, path));
        if let Err(error) = written {
            // Nothing else uses this name, so a half-written copy is only clutter.
            let _ = std::fs::remove_file(&temporary);
            return Err(failed(error));
        }
        Ok(moved)
    }
}

/// A name in `path`'s directory that no other save uses: `config.toml.tmp.<pid>.<n>`. Two
/// saves running at once, in this process or another, never write the same temporary file,
/// so one cannot rename the other's half-written copy into place.
fn temporary_path(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    path.with_extension(format!("toml.tmp.{}.{n}", std::process::id()))
}

/// The 1-based line and column of the byte `offset` in `text`, in characters.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = text.get(..offset).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}

/// The most backups of unreadable settings files kept side by side.
const MAX_BAD_COPIES: u32 = 1000;

/// `config.toml.bad`, else the first of `config.toml.bad.1`, `.bad.2`… that does not exist.
fn free_backup_name(path: &Path) -> Result<PathBuf, ConfigError> {
    let taken = |candidate: &Path| candidate.symlink_metadata().is_ok();
    let first = path.with_extension("toml.bad");
    if !taken(&first) {
        return Ok(first);
    }
    (1..MAX_BAD_COPIES)
        .map(|n| path.with_extension(format!("toml.bad.{n}")))
        .find(|candidate| !taken(candidate))
        .ok_or_else(|| ConfigError::Save("too many unreadable settings files kept".into()))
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
        let saved_port = if config.port == 0 {
            DEFAULT_PORT
        } else {
            config.port
        };
        let port = env_port.unwrap_or(saved_port);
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

    fn temp_config() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("cmux-config-{}", uuid::Uuid::new_v4()));
        let path = dir.join("nested").join("config.toml");
        (dir, path)
    }

    #[test]
    fn a_missing_file_gives_the_defaults_and_settings_round_trip() {
        let (dir, path) = temp_config();
        assert_eq!(AppConfig::load(&path), Ok(AppConfig::default()));

        let config = AppConfig {
            host: "my-mac.example.ts.net".into(),
            port: 4400,
            demo_mode: true,
            local_notifications_enabled: false,
        };
        config.save(&path).unwrap();
        assert_eq!(AppConfig::load(&path), Ok(config));

        std::fs::write(&path, "host = \"my-mac\"").unwrap();
        assert_eq!(AppConfig::load(&path), Ok(saved("my-mac", 0)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_second_bad_file_gets_its_own_backup() {
        let (dir, path) = temp_config();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let first = "port = \"not a number\"";
        let second = "host = [";

        std::fs::write(&path, first).unwrap();
        AppConfig::default().save(&path).unwrap();
        std::fs::write(&path, second).unwrap();
        AppConfig::default().save(&path).unwrap();

        let bad = path.with_extension("toml.bad");
        assert_eq!(
            std::fs::read_to_string(&bad).unwrap(),
            first,
            "the first copy stays"
        );
        assert_eq!(
            std::fs::read_to_string(path.with_extension("toml.bad.1")).unwrap(),
            second
        );
        assert_eq!(AppConfig::load(&path), Ok(AppConfig::default()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_bad_file_is_an_error_and_is_moved_aside_before_the_next_save() {
        let (dir, path) = temp_config();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bad_text = "port = \"not a number\"";
        std::fs::write(&path, bad_text).unwrap();

        let error = AppConfig::load(&path).unwrap_err();
        assert!(matches!(error, ConfigError::Parse(_)), "{error:?}");
        assert!(error.to_string().contains("not valid"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            bad_text,
            "load never writes"
        );

        let bad = path.with_extension("toml.bad");
        assert_eq!(
            AppConfig::default().save(&path).unwrap(),
            Some(bad.clone()),
            "the save says where the file went"
        );
        assert_eq!(
            std::fs::read_to_string(&bad).unwrap(),
            bad_text,
            "kept for the user"
        );
        assert_eq!(AppConfig::load(&path), Ok(AppConfig::default()));

        // A good file is simply replaced, and an older `.bad` copy is left alone.
        assert_eq!(saved("my-mac", 4400).save(&path).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), bad_text);
        assert_eq!(AppConfig::load(&path), Ok(saved("my-mac", 4400)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn errors_name_the_file_and_where_the_toml_breaks() {
        let (dir, path) = temp_config();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let shown = path.display().to_string();

        std::fs::write(&path, "host = \"my-mac\"\nport = \"not a number\"\n").unwrap();
        let parse = AppConfig::load(&path).unwrap_err().to_string();
        assert!(parse.contains(&shown), "{parse}");
        assert!(parse.contains("line 2, column 8"), "{parse}");
        assert!(parse.contains("expected u16"), "{parse}");
        assert!(!parse.contains('\n'), "one line for the banner: {parse}");

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        let read = AppConfig::load(&path).unwrap_err().to_string();
        assert!(read.contains(&shown), "{read}");
        assert!(
            read.contains("directory"),
            "the io error's own text: {read}"
        );

        // A file where the config directory should be makes the save fail.
        std::fs::write(dir.join("blocked"), "").unwrap();
        let other = dir.join("blocked").join("config.toml");
        let save = AppConfig::default().save(&other).unwrap_err().to_string();
        assert!(save.contains(&other.display().to_string()), "{save}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_save_writes_its_own_temporary_file() {
        let (dir, path) = temp_config();
        let first = temporary_path(&path);
        let second = temporary_path(&path);
        assert_ne!(first, second);
        let prefix = format!("config.toml.tmp.{}.", std::process::id());
        for temporary in [&first, &second] {
            assert_eq!(temporary.parent(), path.parent());
            let name = temporary.file_name().unwrap().to_string_lossy();
            assert!(name.starts_with(&prefix), "{name}");
        }

        // A temporary file left by another writer never blocks a save, and a save leaves
        // none of its own behind.
        let parent = path.parent().unwrap();
        std::fs::create_dir_all(path.with_extension("toml.tmp")).unwrap();
        AppConfig::default().save(&path).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(parent)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["config.toml", "config.toml.tmp"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_a_read_error() {
        let (dir, path) = temp_config();
        std::fs::create_dir_all(&path).unwrap();
        assert!(matches!(AppConfig::load(&path), Err(ConfigError::Read(_))));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
