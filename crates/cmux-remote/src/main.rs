//! cmux Remote for Linux.
//!
//! The desktop app arrives in milestone M3 (see `docs/porting-map.md`). Until then this
//! binary only reports its version, so the workspace builds end to end.

use std::io::{ErrorKind, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    let written = writeln!(
        out,
        "cmux-remote {} (pre-alpha: the desktop app is not built yet)",
        env!("CARGO_PKG_VERSION")
    );
    match written {
        // A closed pipe (for example `cmux-remote | head -0`) is not a failure.
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
