//! cmux Remote for Linux.
//!
//! The desktop app arrives in milestone M3 (see `docs/porting-map.md`). Until then this
//! binary only reports its version, so the workspace builds end to end.

use std::io::Write;

fn main() {
    let mut out = std::io::stdout().lock();
    // A closed stdout (for example `cmux-remote | head -0`) is not an error worth reporting.
    let _ = writeln!(
        out,
        "cmux-remote {} (pre-alpha: the desktop app is not built yet)",
        env!("CARGO_PKG_VERSION")
    );
}
