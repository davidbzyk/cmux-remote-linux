//! cmux Remote for Linux.

#![forbid(unsafe_code)]

use std::io::{ErrorKind, Write};
use std::process::ExitCode;

use cmux_remote::cli::{self, Command, Options};

fn main() -> ExitCode {
    let env = std::env::var("CMUX_SKIP_SPLASH").ok();
    match cli::parse(std::env::args().skip(1), env.as_deref()) {
        Ok(Command::Version) => write_out(&format!(
            "cmux-remote {} (pre-alpha)\n",
            env!("CARGO_PKG_VERSION")
        )),
        Ok(Command::Help) => write_out(cli::USAGE),
        Ok(Command::Run(options)) => run_app(options),
        Err(error) => {
            write_err(&format!("cmux-remote: {error}\n{}", cli::USAGE));
            ExitCode::from(2)
        }
    }
}

fn run_app(options: Options) -> ExitCode {
    match cmux_remote::app::run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            write_err(&format!(
                "cmux-remote: could not open the window: {error}\n"
            ));
            ExitCode::FAILURE
        }
    }
}

fn write_out(text: &str) -> ExitCode {
    match std::io::stdout().lock().write_all(text.as_bytes()) {
        // A closed pipe (for example `cmux-remote --version | head -0`) is not a failure.
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn write_err(text: &str) {
    // Nothing useful can be done if stderr is gone.
    let _ = std::io::stderr().lock().write_all(text.as_bytes());
}
