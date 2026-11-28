//! Saving the settings off the UI thread.
//!
//! `@AppStorage` stores each change at once. Here every change goes to one background writer,
//! so typing a host never blocks a frame on the disk. The writer saves the newest settings it
//! has been handed, in order; a change that arrives while a save runs replaces any older one
//! still waiting, so the last write wins. Its report reaches the Settings banner.
//!
//! Closing the window saves on the UI thread a change the writer has not reached. Every save,
//! from the writer or the close, goes through one lock that also records the newest version
//! on disk, so the close waits for a save in flight and an older version never replaces a
//! newer one.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use cmux_client::ChangeNotifier;
use cmux_client::config::{AppConfig, ConfigError};
use tokio::runtime::Handle;
use tokio::sync::watch;

use super::faults::INTERNAL_ERROR;

/// What the writer has done so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SaveReport {
    /// The newest change on disk, or that failed; 0 before the first save ends.
    pub written: u64,
    /// Why the newest save failed; `None` once one succeeds.
    pub error: Option<String>,
    /// Whether any save has succeeded.
    pub saved: bool,
    /// Where a save moved an unreadable settings file.
    pub moved_aside: Option<PathBuf>,
}

/// How the writer saves: [`AppConfig::save`], or a stand-in in tests.
type SaveFn = Arc<dyn Fn(&AppConfig, &Path) -> Result<Option<PathBuf>, ConfigError> + Send + Sync>;

/// The settings file, written by one save at a time.
struct Disk {
    path: PathBuf,
    save: SaveFn,
    /// The newest version written to the file; 0 before any.
    newest: Mutex<u64>,
}

impl Disk {
    /// Writes `config` as `version`, after any save in flight, unless that version or a newer
    /// one is already on disk. Returns where an unreadable file was moved.
    fn write(&self, version: u64, config: &AppConfig) -> Result<Option<PathBuf>, ConfigError> {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        if *newest >= version {
            return Ok(None);
        }
        let moved = (self.save)(config, &self.path)?;
        *newest = version;
        Ok(moved)
    }
}

/// The settings writer. Dropping it saves a change the writer has not reached yet.
pub(crate) struct ConfigWriter {
    disk: Option<Arc<Disk>>,
    latest: watch::Sender<(u64, AppConfig)>,
    report: watch::Receiver<SaveReport>,
}

impl ConfigWriter {
    /// Starts the writer for `path` on `runtime`. With no path, changes are kept in memory.
    pub(crate) fn start(
        runtime: &Handle,
        path: Option<PathBuf>,
        config: &AppConfig,
        notifier: ChangeNotifier,
    ) -> Self {
        Self::start_with(
            runtime,
            path,
            config,
            notifier,
            Arc::new(|config, path| config.save(path)),
        )
    }

    fn start_with(
        runtime: &Handle,
        path: Option<PathBuf>,
        config: &AppConfig,
        notifier: ChangeNotifier,
        save: SaveFn,
    ) -> Self {
        let (latest, mut changes) = watch::channel((0, config.clone()));
        let (reports, report) = watch::channel(SaveReport::default());
        let disk = path.map(|path| {
            Arc::new(Disk {
                path,
                save,
                newest: Mutex::new(0),
            })
        });
        if let Some(disk) = disk.clone() {
            drop(runtime.spawn(async move {
                // Ends when the writer is dropped.
                while changes.changed().await.is_ok() {
                    let (version, config) = changes.borrow_and_update().clone();
                    let disk = disk.clone();
                    let saved =
                        tokio::task::spawn_blocking(move || disk.write(version, &config)).await;
                    let outcome = match saved {
                        Ok(Ok(moved)) => Ok(moved),
                        Ok(Err(error)) => Err(error.to_string()),
                        Err(_) => Err(format!("{INTERNAL_ERROR}: the settings save stopped")),
                    };
                    reports.send_modify(|report| {
                        report.written = version;
                        match outcome {
                            Ok(moved) => {
                                report.error = None;
                                report.saved = true;
                                if moved.is_some() {
                                    report.moved_aside = moved;
                                }
                            }
                            Err(error) => {
                                log::warn!("settings: {error}");
                                report.error = Some(error);
                            }
                        }
                    });
                    notifier.notify();
                }
            }));
        }
        Self {
            disk,
            latest,
            report,
        }
    }

    /// Hands `config` to the writer.
    pub(crate) fn save(&self, config: &AppConfig) {
        if self.disk.is_none() {
            return;
        }
        self.latest.send_modify(|(version, latest)| {
            *version += 1;
            latest.clone_from(config);
        });
    }

    /// The writer's report.
    pub(crate) fn report(&self) -> SaveReport {
        self.report.borrow().clone()
    }

    /// Whether every change has been written or has failed.
    pub(crate) fn is_idle(&self) -> bool {
        self.report.borrow().written == self.latest.borrow().0
    }
}

impl Drop for ConfigWriter {
    fn drop(&mut self) {
        // The window is closing: once any save in flight ends, write the newest change on
        // this thread unless it is already on disk.
        if let Some(disk) = &self.disk {
            let (version, config) = self.latest.borrow().clone();
            if let Err(error) = disk.write(version, &config) {
                log::warn!("settings: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("cmux-remote-writer-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    fn wait_idle(writer: &ConfigWriter) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !writer.is_idle() {
            assert!(Instant::now() < deadline, "the writer never caught up");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn host(host: &str) -> AppConfig {
        AppConfig {
            host: host.to_owned(),
            ..AppConfig::default()
        }
    }

    #[test]
    fn the_last_change_wins() {
        let runtime = runtime();
        let dir = Dir::new("last");
        let path = dir.0.join("config.toml");
        let writer = ConfigWriter::start(
            runtime.handle(),
            Some(path.clone()),
            &AppConfig::default(),
            ChangeNotifier::none(),
        );
        for typed in ["m", "my", "my-", "my-m", "my-ma", "my-mac"] {
            writer.save(&host(typed));
        }
        wait_idle(&writer);
        assert_eq!(AppConfig::load(&path).unwrap().host, "my-mac");
        let report = writer.report();
        assert!(report.saved);
        assert_eq!(report.error, None);
    }

    #[test]
    fn a_failed_save_is_reported_until_one_succeeds() {
        let runtime = runtime();
        let dir = Dir::new("fail");
        // A file where the config directory should be makes every save fail.
        let blocked = dir.0.join("settings");
        std::fs::write(&blocked, "").unwrap();
        let path = blocked.join("config.toml");
        let writer = ConfigWriter::start(
            runtime.handle(),
            Some(path.clone()),
            &AppConfig::default(),
            ChangeNotifier::none(),
        );
        writer.save(&host("my-mac"));
        wait_idle(&writer);
        let error = writer.report().error.unwrap();
        assert!(error.starts_with("could not save the settings"), "{error}");

        std::fs::remove_file(&blocked).unwrap();
        writer.save(&host("my-mac"));
        wait_idle(&writer);
        assert_eq!(writer.report().error, None);
        assert_eq!(AppConfig::load(&path).unwrap().host, "my-mac");
    }

    #[test]
    fn the_report_says_where_an_unreadable_file_went() {
        let runtime = runtime();
        let dir = Dir::new("moved");
        let path = dir.0.join("config.toml");
        std::fs::write(&path, "port = \"x\"").unwrap();
        let writer = ConfigWriter::start(
            runtime.handle(),
            Some(path.clone()),
            &AppConfig::default(),
            ChangeNotifier::none(),
        );
        writer.save(&host("my-mac"));
        wait_idle(&writer);
        assert_eq!(
            writer.report().moved_aside,
            Some(path.with_extension("toml.bad"))
        );
    }

    #[test]
    fn dropping_the_writer_saves_what_it_has_not_reached() {
        let runtime = runtime();
        let dir = Dir::new("drop");
        let path = dir.0.join("config.toml");
        let writer = ConfigWriter::start(
            runtime.handle(),
            Some(path.clone()),
            &AppConfig::default(),
            ChangeNotifier::none(),
        );
        writer.save(&host("my-mac"));
        drop(writer);
        // The close waits for a save in flight, so the file is right once it returns.
        assert_eq!(AppConfig::load(&path).unwrap().host, "my-mac");
    }

    #[test]
    fn closing_during_a_save_still_leaves_the_newest_settings() {
        let runtime = runtime();
        let dir = Dir::new("close");
        let path = dir.0.join("config.toml");
        // The first save signals that it started, waits to be released, saves, then signals
        // that it finished.
        let (started, started_rx) = std::sync::mpsc::channel();
        let (finished, finished_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(Some(release_rx));
        let save: SaveFn = Arc::new(move |config, path| {
            let Some(release) = held.lock().unwrap().take() else {
                return config.save(path);
            };
            started.send(()).unwrap();
            release.recv().unwrap();
            let saved = config.save(path);
            finished.send(()).unwrap();
            saved
        });
        let writer = ConfigWriter::start_with(
            runtime.handle(),
            Some(path.clone()),
            &AppConfig::default(),
            ChangeNotifier::none(),
            save,
        );
        writer.save(&host("old"));
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // The window closes with a newer change while the old one is still being written.
        writer.save(&host("new"));
        let closing = std::thread::spawn(move || drop(writer));
        std::thread::sleep(Duration::from_millis(50));
        release.send(()).unwrap();
        finished_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        closing.join().unwrap();
        assert_eq!(AppConfig::load(&path).unwrap().host, "new");
    }

    #[test]
    fn with_no_path_nothing_is_written() {
        let runtime = runtime();
        let writer = ConfigWriter::start(
            runtime.handle(),
            None,
            &AppConfig::default(),
            ChangeNotifier::none(),
        );
        writer.save(&host("my-mac"));
        assert!(writer.is_idle());
        assert_eq!(writer.report(), SaveReport::default());
    }
}
