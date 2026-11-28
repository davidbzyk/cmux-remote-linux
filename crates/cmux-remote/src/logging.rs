//! The stderr logger: the one writer to stderr while the app runs. Linux addition; iOS logs
//! through `os_log`.
//!
//! Records at `warn` and above print by default. `RUST_LOG` set to a level name (`off`,
//! `error`, `warn`, `info`, `debug` or `trace`, any case) changes that; any other value keeps
//! `warn`. Only the app's own crates log here. Dependencies such as the WebSocket and D-Bus
//! libraries can log frames or headers at debug level, and those carry terminal rows and the
//! bearer, so their records are dropped. The app's own log calls never include the bearer,
//! typed text or rows.
//!
//! The default panic hook prints the panic's message to stderr, and a message could hold
//! anything. It is replaced with one that logs where the panic happened and nothing else.

use std::io::Write;
use std::panic::Location;

use log::{LevelFilter, Log, Metadata, Record};

/// The crates whose records are printed.
const OWN_CRATES: [&str; 4] = ["cmux_client", "cmux_proto", "cmux_remote", "cmux_term"];

struct StderrLogger;

static LOGGER: StderrLogger = StderrLogger;

impl Log for StderrLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level() && is_own(metadata.target())
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            // Nothing useful can be done if stderr is gone.
            let _ = writeln!(std::io::stderr().lock(), "{}", line(record));
        }
    }

    fn flush(&self) {
        let _ = std::io::stderr().lock().flush();
    }
}

/// Installs the logger at the level `RUST_LOG` names, `warn` by default, and the panic hook.
/// A second call does nothing.
pub fn install() {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(level_from(std::env::var("RUST_LOG").ok().as_deref()));
        std::panic::set_hook(Box::new(|info| {
            log::error!("{}", panic_line(info.location()));
        }));
    }
}

/// What the panic hook logs: the place, never the message.
fn panic_line(location: Option<&Location<'_>>) -> String {
    match location {
        Some(location) => format!(
            "a thread panicked at {}:{}",
            location.file(),
            location.line()
        ),
        None => "a thread panicked".to_owned(),
    }
}

/// The level for a `RUST_LOG` value.
pub fn level_from(value: Option<&str>) -> LevelFilter {
    value
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(LevelFilter::Warn)
}

/// Whether `target` belongs to one of the app's crates.
fn is_own(target: &str) -> bool {
    OWN_CRATES.iter().any(|name| {
        target
            .strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    })
}

/// One printed line.
fn line(record: &Record<'_>) -> String {
    format!(
        "cmux-remote: {} {}: {}",
        record.level().as_str().to_lowercase(),
        record.target(),
        record.args()
    )
}

#[cfg(test)]
mod tests {
    use log::Level;

    use super::*;

    #[test]
    fn rust_log_picks_the_level_and_warn_is_the_default() {
        assert_eq!(level_from(None), LevelFilter::Warn);
        assert_eq!(level_from(Some("debug")), LevelFilter::Debug);
        assert_eq!(level_from(Some(" INFO ")), LevelFilter::Info);
        assert_eq!(level_from(Some("off")), LevelFilter::Off);
        assert_eq!(level_from(Some("cmux_client=debug")), LevelFilter::Warn);
        assert_eq!(level_from(Some("")), LevelFilter::Warn);
    }

    #[test]
    fn only_the_apps_crates_are_printed() {
        assert!(is_own("cmux_client"));
        assert!(is_own("cmux_client::ws"));
        assert!(is_own("cmux_remote::wiring::faults"));
        assert!(!is_own("cmux_clientele"));
        assert!(!is_own("tungstenite::protocol"));
        assert!(!is_own("zbus"));
    }

    #[test]
    fn a_panic_is_logged_by_place_only() {
        let here = Location::caller();
        assert_eq!(
            panic_line(Some(here)),
            format!("a thread panicked at {}:{}", here.file(), here.line())
        );
        assert_eq!(panic_line(None), "a thread panicked");
    }

    #[test]
    fn a_line_names_the_level_and_the_target() {
        let args = format_args!("send queue full");
        let record = Record::builder()
            .level(Level::Warn)
            .target("cmux_client::ws")
            .args(args)
            .build();
        assert_eq!(
            line(&record),
            "cmux-remote: warn cmux_client::ws: send queue full"
        );
    }
}
