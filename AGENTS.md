# AGENTS.md

Instructions for AI coding agents working in this repository. Humans should read
[CONTRIBUTING.md](CONTRIBUTING.md), which has the full rules.

## What this is

cmux Remote for Linux: a Rust and egui desktop app that reads and drives the terminals in
cmux on a Mac, over Tailscale. It is a port of the iOS app cmux Remote and talks to the
existing `cmux-relay` daemon. The relay needs no changes. One optional feature, terminal
history, uses `surface.read_history`, which only the relay fork adds; without it that feature
stays off. The project is pre-alpha.

## Commands

```bash
cargo build --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

Run all four checks before you say work is done, and report the real output. The toolchain
is pinned in `rust-toolchain.toml` (Rust 1.95.0, edition 2024).

## Crate map

| Crate | Role |
|---|---|
| `crates/cmux-proto` | Wire contract: serde models, envelopes, push frames, diff ops, screen checksum, key encoder, inbox classification, upload and artifact contracts |
| `crates/cmux-term` | ANSI row parser, cell grid, glyph widths, palette |
| `crates/cmux-client` | Relay connection: pairing, WebSocket session, reconnect, stores |
| `crates/cmux-remote` | The egui app, binary `cmux-remote` |

Dependencies point one way: `cmux-remote` uses `cmux-client` and `cmux-term`, and all of
them use `cmux-proto`.

## Rules

- **Port, do not invent.** The port source is the Swift app at upstream commit
  [`87bf21f`](https://github.com/NewTurn2017/cmux-remote/tree/87bf21f) of cmux Remote (relay and app version 1.1.4). Read the Swift file, port its behavior and edge cases, and record the
  Swift to Rust mapping in `docs/porting-map.md`. If the Swift source is silent, stop and
  ask instead of guessing at protocol behavior.
- **Test first.** Write the failing test before the code. Reuse the fixtures under
  `crates/cmux-proto/tests/fixtures/` where they apply.
- **No unsafe code.** `#![forbid(unsafe_code)]` is set. Non-test code also avoids `unwrap`,
  `expect`, `panic!`, `todo!`, `dbg!`, and printing to stdout or stderr.
- **Never log bearer tokens or terminal rows.** Redact the token in `Debug` output. Do not
  put terminal contents in notifications, logs, or panics.
- **No personal data in the repo.** No real tailnet IPs, hostnames, usernames, emails, or home
  paths in code, docs, tests, or fixtures. Use `100.x.y.z`, `my-mac`, `you@example.com`.
- **No cmux source code.** Never paste it in.
- **Colors come from tokens.** View code uses semantic tokens from the theme module, never
  raw hex values. Add the token first. See [DESIGN.md](DESIGN.md).
- **Small diffs.** One feature per pull request. Imperative, sentence-case commit subject
  with no prefix, and a body that explains why.
- **Branches only.** After the baseline commit, never commit to `main` directly. Until the
  first public release the repository is local only: each milestone gets its own branch (in a
  git worktree at `.worktrees/<slug>` when milestones run in parallel), starts with a spec in
  `docs/specs/`, and merges into `main` once the four checks pass. A local code review runs at
  milestone checkpoints. After the repository is published, every change goes through a pull
  request.
- **Plain English in docs.** Mark unbuilt features as planned. Hedges do not count as evidence:
  write "verified" or "not verified".
