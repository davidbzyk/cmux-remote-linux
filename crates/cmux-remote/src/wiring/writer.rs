//! Saving the settings off the UI thread.
//!
//! `@AppStorage` stores each change at once. Here every change goes to one background writer,
//! so typing a host never blocks a frame on the disk. The writer saves the newest settings it
//! has been handed, in order; a change that arrives while a save runs replaces any older one
//! still waiting, so the last write wins. Its report reaches the Settings banner.

use std::path::PathBuf;

use cmux_client::ChangeNotifier;
use cmux_client::config::AppConfig;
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

/// The settings writer. Dropping it saves a change the writer has not reached yet.
pub(crate) struct ConfigWriter {
    path: Option<PathBuf>,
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
        let (latest, mut changes) = watch::channel((0, config.clone()));
        let (reports, report) = watch::channel(SaveReport::default());
        if let Some(path) = path.clone() {
            drop(runtime.spawn(async move {
                // Ends when the writer is dropped.
                while changes.changed().await.is_ok() {
                    let (version, config) = changes.borrow_and_update().clone();
                    let path = path.clone();
                    let saved = tokio::task::spawn_blocking(move || config.save(&path)).await;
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
            path,
            latest,
            report,
        }
    }

    /// Hands `config` to the writer.
    pub(crate) fn save(&self, config: &AppConfig) {
        if self.path.is_none() {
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
        // The window is closing: save on this thread what the writer has not reached.
        if let Some(path) = &self.path
            && !self.is_idle()
        {
            let config = self.latest.borrow().1.clone();
            if let Err(error) = config.save(path) {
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
        // The background save may still be finishing; either way the file ends right.
        let deadline = Instant::now() + Duration::from_secs(5);
        while AppConfig::load(&path).map(|c| c.host).unwrap_or_default() != "my-mac" {
            assert!(Instant::now() < deadline, "the change was lost");
            std::thread::sleep(Duration::from_millis(2));
        }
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
