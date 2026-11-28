//! Command-line flags.

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Open the app.
    Run(Options),
    /// Print the version and exit.
    Version,
    /// Print usage and exit.
    Help,
}

/// Options for running the app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// `--demo`: start in demo mode, with no relay. `AppOptions::from_process` reads the
    /// flag from the arguments again, with `--cmux-fake-relay` and `--cmux-real-relay`.
    pub demo: bool,
    /// `--cmux-skip-splash` or `CMUX_SKIP_SPLASH=1`: skip the boot splash.
    pub skip_splash: bool,
}

/// A flag the app does not know.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown argument: {0}")]
pub struct UnknownArgument(pub String);

/// Usage text for `--help`.
pub const USAGE: &str = "\
usage: cmux-remote [--demo] [--cmux-skip-splash] [--cmux-fake-relay | --cmux-real-relay]
       cmux-remote --version | --help

  --demo              start in demo mode, with no Mac or relay
  --cmux-skip-splash  skip the boot splash (also CMUX_SKIP_SPLASH=1)
  --cmux-fake-relay   run on the demo relay (also CMUX_FAKE_RELAY=1)
  --cmux-real-relay   use the real relay even when the fake one is asked for
                      (also CMUX_REAL_RELAY=1)
  -V, --version       print the version
  -h, --help          print this help
";

/// Parses the arguments after the program name. `skip_splash_env` is the value of
/// `CMUX_SKIP_SPLASH`, if set.
pub fn parse<I, S>(args: I, skip_splash_env: Option<&str>) -> Result<Command, UnknownArgument>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut options = Options {
        demo: false,
        skip_splash: skip_splash_env == Some("1"),
    };
    for arg in args {
        match arg.as_ref() {
            "-V" | "--version" => return Ok(Command::Version),
            "-h" | "--help" => return Ok(Command::Help),
            "--demo" => options.demo = true,
            "--cmux-skip-splash" => options.skip_splash = true,
            // `AppOptions::from_process` reads these from the arguments itself.
            "--cmux-fake-relay" | "--cmux-real-relay" => {}
            other => return Err(UnknownArgument(other.to_owned())),
        }
    }
    Ok(Command::Run(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_arguments_runs_with_the_splash() {
        assert_eq!(
            parse(Vec::<String>::new(), None),
            Ok(Command::Run(Options::default()))
        );
    }

    #[test]
    fn flags_and_env_skip_the_splash() {
        let run = |skip| {
            Ok(Command::Run(Options {
                demo: false,
                skip_splash: skip,
            }))
        };
        assert_eq!(parse(["--cmux-skip-splash"], None), run(true));
        assert_eq!(parse(Vec::<String>::new(), Some("1")), run(true));
        // Like the Swift check, only the exact value 1 counts.
        assert_eq!(parse(Vec::<String>::new(), Some("true")), run(false));
    }

    #[test]
    fn demo_version_help_and_unknown() {
        assert_eq!(
            parse(["--demo"], None),
            Ok(Command::Run(Options {
                demo: true,
                skip_splash: false
            }))
        );
        assert_eq!(parse(["--demo", "--version"], None), Ok(Command::Version));
        assert_eq!(
            parse(["--cmux-fake-relay", "--cmux-real-relay"], None),
            Ok(Command::Run(Options::default()))
        );
        assert_eq!(parse(["-h"], None), Ok(Command::Help));
        assert_eq!(
            parse(["--nope"], None),
            Err(UnknownArgument("--nope".into()))
        );
    }
}
