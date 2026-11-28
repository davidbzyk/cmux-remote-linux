# Contributing

Thanks for helping. Issues and pull requests are welcome. This project is a Rust port of the
iOS app [cmux Remote](https://github.com/NewTurn2017/cmux-remote), and most of the rules
below exist to keep it a faithful one.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Dev setup

1. Install [rustup](https://rustup.rs). The repository pins the toolchain in
   `rust-toolchain.toml` (Rust 1.95.0, edition 2024), and rustup installs it the first time
   you run `cargo` or `rustup toolchain install` in the checkout.
2. Install [cargo-deny](https://github.com/EmbarkStudios/cargo-deny): `cargo install cargo-deny --locked`.
3. Clone and build:

```bash
git clone https://github.com/davidbzyk/cmux-remote-linux.git
cd cmux-remote-linux
cargo build --workspace
```

To work against a real relay you need a Mac running cmux and `cmux-relay`, and both machines
on the same tailnet. See the [README](README.md#quickstart). Most work needs no relay at all:
the protocol and terminal crates are tested against fixtures, and the app will have a
`--demo` mode.

## Checks

Run all four before you open a pull request. CI runs the same commands.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

`#![forbid(unsafe_code)]` applies to every crate. The workspace lints also reject `unwrap`,
`expect`, `panic!`, `todo!`, `dbg!`, and printing to stdout or stderr in non-test code.

## The porting rule

Behavior is ported from the pinned upstream Swift source, not invented here.

- Find the Swift file that defines the behavior and port what it does, including its edge
  cases. If the Swift code and your idea of the protocol disagree, the Swift code wins.
- Record each port in [`docs/porting-map.md`](docs/porting-map.md): the Swift file, the Rust
  module that replaces it, and any deliberate difference.
- Do not invent protocol behavior. If the Swift source does not cover a case, open an issue
  or a spec under `docs/specs/` before writing code.
- Never paste cmux source code into this repository. We keep this side license-clean.
  See [NOTICE](NOTICE) and the README's license section.

## How we work

- **Test first.** Write the failing test, then the code. Port the upstream test or fixture
  when one exists.
- **One feature per pull request**, with a small diff. Split refactors from behavior changes.
- **Larger ideas** (a new transport, a new auth model) start as a design doc under
  `docs/specs/`. The pull request template asks you to link it.
- **Branches and worktrees only.** Do your work on a branch, ideally in a git worktree under
  `.worktrees/<slug>` (the directory is git-ignored), and open a pull request. Do not push
  to `main`.
- **No personal data** in code, docs, tests, or fixtures: no real tailnet IPs, hostnames,
  usernames, emails, or home directory paths. Use placeholders such as `100.x.y.z`,
  `my-mac`, and `you@example.com`.
- **Never log or print a bearer token or terminal rows**, even in tests or debug code.
- **Docs use plain English.** Lead with what matters, keep paragraphs short, and mark
  unbuilt features as planned.

## Commit messages

- The subject is one imperative, sentence-case sentence with no prefix and no trailing
  period, for example `Reject diff ops with out-of-range row indexes`.
- The body explains why the change is needed. The diff already shows what changed.

## Bug reports

Use the bug report form. Include:

- the relay log lines around the problem, from `~/.cmuxremote/log/stderr.log` on the Mac
  (remove tailnet IPs, hostnames, emails, and tokens first),
- the output of `cmux --version` on the Mac,
- your distro and desktop (for example Arch with Hyprland, or Ubuntu with GNOME),
- the app version or commit.

Security problems go through the private form instead. See [SECURITY.md](SECURITY.md).
