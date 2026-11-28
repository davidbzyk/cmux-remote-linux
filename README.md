# cmux Remote for Linux

> Unofficial Linux desktop remote for [cmux](https://github.com/manaflow-ai/cmux)
> on your Mac, over Tailscale.

cmux Remote for Linux is a native desktop app, written in Rust with egui, that reads and
drives the terminals running inside cmux on your Mac. It is a port of the iOS app
[cmux Remote](https://github.com/NewTurn2017/cmux-remote) and looks the same: Tokyo Night
colors, with Departure Mono and Geist Mono type.

It connects to the `cmux-relay` daemon that already runs on your Mac, on port 4399, as one
more paired device. A phone and one or more Linux PCs can be connected at the same time.
The relay needs no changes. The client reaches the relay over your Tailscale network, never
the public internet. Note that the relay itself listens on all of the Mac's interfaces by
default (`listen` in `relay.json`, default `0.0.0.0:4399`).

It targets Arch Linux (including Omarchy, with Hyprland on Wayland) and Ubuntu (GNOME).

This is a community project. It is **not** built or endorsed by Manaflow, the makers of cmux.

---

## Status

**Pre-alpha. There is no usable app yet.**

What exists today:

- A Cargo workspace with four crates, a pinned toolchain (Rust 1.95.0, edition 2024), and CI.
- `cmux-proto`, the wire contract, ported from the iOS app's SharedKit along with its Swift
  tests, the relay's diff fixtures, and property tests for untrusted input.
- `cmux-term`, `cmux-client`, and `cmux-remote` as empty skeletons. The `cmux-remote` binary
  prints its version and exits.
- Project documentation and licensing.

What does not exist yet: the terminal parser, the relay connection, pairing, and every
screen. The [Roadmap](#roadmap) lists the order they arrive in. Everything under
[Features](#features) is planned.

---

## Why?

cmux is a Mac-native terminal for AI coding agents. When you work from a Linux machine, its
workspaces are out of reach. cmux Remote for Linux gives you a window onto the same
workspaces from a Linux desktop. The Mac still does all the work, and the Linux app is a
remote.

---

## Architecture

```
Linux PC                  Tailscale                Mac
┌─────────────────────┐                            ┌────────────────────────────────┐
│ cmux Remote (Rust)  │── HTTP + WS ──────────────▶│ cmux-relay (Swift, launchd)    │
│  · workspaces       │   (WireGuard encrypts)     │  · HTTP routes                 │
│  · terminal mirror  │                            │  · /v1/ws WebSocket            │
│  · command composer │◀── screen diffs, events ───│  · DiffEngine                  │
│  · notifications    │                            │  · Tailscale whois auth        │
└─────────────────────┘                            │  · per-device bearer tokens    │
                                                   │                                │
iPhone                                             │                                │
┌─────────────────────┐                            │                                │
│ cmux Remote (iOS)   │── HTTP + WS ──────────────▶│                                │
└─────────────────────┘                            └─────────────┬──────────────────┘
                                                                 │ Unix socket
                                                                 │ JSON-RPC
                                                                 ▼
                                                   ┌────────────────────────────────┐
                                                   │ cmux.app                       │
                                                   └────────────────────────────────┘
```

Two pieces are involved:

1. **`cmux-relay`** is a small Swift daemon on the Mac that runs cmux. It speaks to cmux over
   a local Unix socket and serves HTTP and a WebSocket on your tailnet. It comes from the
   iOS project and is unchanged. If you already use cmux Remote on a phone, it is already
   running.
2. **cmux Remote for Linux** is this app. It talks only to your own relay.

This repository ships no cmux source code. The app is a network client for the relay's
protocol.

---

## Features

Everything in this list is planned. Milestones are in the [Roadmap](#roadmap).

### Workspaces and surfaces

- List, open, create, rename, and close workspaces (M3).
- A surface chip bar to switch, create, and close terminal surfaces (M4).

### Terminal mirror

- Live mirror of any terminal surface from screen diffs, with checksum-based recovery (M1, M2, M4).
- ANSI 256-color and true-color rendering, and correct width for East Asian wide glyphs (M1).
- Tokyo Night palette with Departure Mono and Geist Mono (M3).
- A battery badge for the connected Mac (M4).

### Input

- A command composer that sends text and Enter in one step (M4).
- A shortcut key grid (esc, arrows, tab, Ctrl-C, and more) (M4).
- Keyboard passthrough when the terminal has focus, and Ctrl+wheel zoom (M4).
- Attach files by picking or dragging them in. Files are saved on the Mac under
  `~/Downloads/cmux-remote/` and the saved path goes into the composer (M6).

### Notifications

- An INBOX tab for cmux notifications, including "needs input" prompts (M5).
- Desktop notifications through D-Bus. They show only the title and body cmux sent, never
  terminal rows (M5).

### Terminal artifacts

- Open images that terminal programs produce, in a viewer (M6).

### Security

- Tailnet-only hosts, bearer token in the Secret Service, no telemetry. See
  [SECURITY.md](SECURITY.md) and [PRIVACY.md](PRIVACY.md).

### Languages

- English, plus Korean localization carried over from the iOS app (M7).

---

## Known limits

- **Focus contention.** Keys sent from a client need cmux focus on the Mac. If your phone and
  a Linux PC type at the same moment, they steal focus from each other.
- **No offline notifications.** Desktop notifications arrive only while the app is running.
  There is no push service for Linux.
- **Fast hello.** The relay requires the client's hello frame within 100 ms of the WebSocket
  upgrade, so the client has to send it right away.
- **Tagged nodes (not verified).** A tagged Tailscale node has no user login, so it does not
  match the Mac's login. How to allow one through `allow_login` has not been tested.

---

## Requirements

### Mac (the relay)

- macOS 13 or newer.
- [cmux](https://github.com/manaflow-ai/cmux), installed and running.
- `cmux-relay` from the [cmux Remote](https://github.com/NewTurn2017/cmux-remote) project,
  installed and running on port 4399.
- Tailscale, signed in.

### Linux PC

- Arch Linux (Omarchy, Hyprland) or Ubuntu (GNOME). Other distributions are untested.
- Tailscale, signed in, on a tailnet that can reach the Mac.
- A Secret Service provider, such as GNOME Keyring, to store the bearer token. Without one,
  the app falls back to a `0600` file.
- To build from source: [rustup](https://rustup.rs). The repository pins Rust 1.95.0.

### Network

- Tailscale on both ends. No Funnel and no public hostname.
- The client only dials tailnet-shaped addresses: `100.64.0.0/10` IPs, full MagicDNS names
  ending in `.ts.net`, and `localhost` or `127.0.0.1` for development. This is a check on the
  address you type; it cannot prove the route runs through Tailscale.

---

## Quickstart

> The app cannot pair or show terminals yet. Steps 1 to 3 work today. Step 4 describes the
> intended flow.

### 1. Check the Mac

On the Mac:

```bash
cmux --version        # cmux is installed
tailscale status      # Tailscale is signed in and online
```

If you have not installed the relay, follow the install steps in the
[cmux Remote](https://github.com/NewTurn2017/cmux-remote) README. If your phone already
pairs with this Mac, the relay is installed. This client targets relay version 1.1.4
(upstream commit [`87bf21f`](https://github.com/NewTurn2017/cmux-remote/tree/87bf21f)). Relay 2.0.0 is not verified.

### 2. Confirm the relay is up

From the Linux PC, using the Mac's Tailscale address (`tailscale ip -4` on the Mac prints it):

```bash
curl -s http://100.x.y.z:4399/v1/health
# {"ok":true}   <- the relay is healthy and reachable
```

If this fails, see [Troubleshooting connection](#troubleshooting-connection).

### 3. Build the app

```bash
git clone https://github.com/davidbzyk/cmux-remote-linux.git
cd cmux-remote-linux
cargo build --release
./target/release/cmux-remote
```

rustup installs the pinned toolchain on the first build. At this stage the binary prints
its version and exits.

### 4. Pair this computer (planned)

When the app shell lands (M3), pairing will work like this:

1. Enter the Mac's Tailscale IP or full MagicDNS name (`my-mac.<tailnet>.ts.net`) and port
   `4399` in Settings.
2. The app sends `POST /v1/devices/me/register` with no body. The relay identifies the
   caller with Tailscale whois and returns a bearer token bound to this computer's
   Tailscale node key.
3. The app stores the token in the Secret Service.

A computer on the same Tailscale login as the Mac pairs automatically. A different login
needs an extra step on the Mac: add the login to `allow_login` in
`~/.cmuxremote/relay.json`, then restart the relay (see [Configuration](#configuration)).

Each device gets its own bearer token. Revoke one on the Mac with:

```bash
~/.cmuxremote/bin/cmux-relay devices revoke <id>
```

On the Linux side, Unpair calls `DELETE /v1/devices/me` on the relay and removes the stored
credentials.

---

## Configuration

### Linux app (planned)

| What | Where |
|---|---|
| Relay host and port, preferences | `$XDG_CONFIG_HOME/cmux-remote/config.toml` |
| Bearer token and device id | Secret Service, through the `keyring` crate |
| Fallback for the token and device id | A `0600` file in `$XDG_STATE_HOME/cmux-remote/` |
| Cache | `$XDG_CACHE_HOME/cmux-remote/` |

The XDG variables default to `~/.config`, `~/.local/state`, and `~/.cache` when unset.
Credentials are wiped when you change the relay host.

### Mac relay

The relay reads `~/.cmuxremote/relay.json`. It pairs devices on the same Tailscale login as
the Mac automatically. To allow another login, add it:

```json
{
  "listen":      "0.0.0.0:4399",
  "allow_login": ["you@example.com"],
  "default_fps": 15,
  "idle_fps":    5
}
```

Then restart the relay:

```bash
launchctl kickstart -k "gui/$(id -u)/com.genie.cmuxremote"
```

Find the login in the Tailscale admin console. The cmux Remote
[README](https://github.com/NewTurn2017/cmux-remote) documents the rest of the relay
configuration.

---

## Troubleshooting connection

If the app cannot connect, run these checks in order. Most problems end at step 1 or 2.
Checks marked Mac run on the Mac, and checks marked Linux run on this PC.

| Check | Command | If it fails |
|---|---|---|
| 1. Is cmux running? (Mac) | `cmux --version` | Launch cmux, then restart the relay with `launchctl kickstart -k "gui/$(id -u)/com.genie.cmuxremote"` |
| 2. Is the relay up? (Mac) | `curl -s http://$(tailscale ip -4):4399/v1/health` returns `{"ok":true}` when healthy | Restart the relay as above. If it is still down, re-run the relay installer from the cmux Remote repository |
| 3. Can this PC reach it? (Linux) | `curl -s http://100.x.y.z:4399/v1/health` | Check step 4. Check that the Mac is not asleep |
| 4. Is Tailscale online on both ends? | `tailscale status` | Sign in on both machines, on the same tailnet |
| 5. Right address in the app? | `tailscale ip -4` on the Mac | Use this IP, or the full `.ts.net` name, with port `4399` |
| 6. What does the relay say? (Mac) | `tail -n 40 ~/.cmuxremote/log/stderr.log` | See the log fixes below |

Log fixes:

- `cmux event stream unavailable: socketMissing`: cmux is not running. Launch it, then
  restart the relay.
- Repeated `Connection refused`: cmux moved its socket. Re-run the relay installer.
- `registration denied`: this computer's Tailscale login is not allowed. Add it to
  `allow_login` in `~/.cmuxremote/relay.json`, then restart the relay.
- The health check passes but the app shows "waiting for relay": the relay cannot yet
  resolve the Mac's own Tailscale identity. The app retries. If it persists, check
  `tailscale status` on the Mac.
- "Pairing was removed on the Mac": the bearer was revoked. Unpair in Settings, then pair again.

A healthy relay start logs `starting cmux-relay on 0.0.0.0:4399`, then `listening`, then
`cmux event stream attached`.

---

## Roadmap

- [x] Baseline: Cargo workspace, pinned toolchain, CI, documentation
- [x] `cmux-proto`: the wire contract, ported from the iOS app's SharedKit
- [ ] M1: `cmux-term`, the ANSI row parser and cell grid
- [ ] M2: `cmux-client`: pairing, WebSocket session, reconnect
- [ ] M3: App shell: window, theme, tabs, Settings, Workspaces list, `--demo` mode
- [ ] M4: ACTIVE terminal view: header, battery badge, surface chips, terminal canvas,
      command composer, shortcut keys, keyboard passthrough
- [ ] M5: INBOX and desktop notifications (D-Bus)
- [ ] M6: Attachments (chunked upload) and terminal artifacts (image viewer)
- [ ] M7: Packaging (`.desktop`, AUR `PKGBUILD`, `.deb` through cargo-deb, release workflow)
      and Korean localization
- [ ] v0.1.0: tagged at parity with the iOS app

Non-goals: public internet exposure (Tailscale Funnel), multi-user sharing, changes to the
relay, and server-side persistence beyond the live session.

---

## Project layout

```
cmux-remote-linux/
├─ README.md
├─ LICENSE / NOTICE
├─ SECURITY.md / PRIVACY.md
├─ CONTRIBUTING.md / CODE_OF_CONDUCT.md / AGENTS.md
├─ CHANGELOG.md
├─ DESIGN.md                # Tokyo Night tokens, type, layout
├─ deny.toml                # cargo-deny: advisories, licenses, bans, sources
├─ rust-toolchain.toml      # Rust 1.95.0
├─ assets/
│  └─ fonts/                # Departure Mono, Geist Mono, and their licenses
├─ docs/
│  ├─ protocol.md           # the relay wire contract
│  ├─ porting-map.md        # Swift to Rust mapping and deliberate divergences
│  └─ specs/                # one short spec per pull request
├─ crates/
│  ├─ cmux-proto/           # wire contract: models, envelopes, diffs, checksum, keys
│  ├─ cmux-term/            # ANSI parser, cell grid, glyph widths, palette
│  ├─ cmux-client/          # relay connection, pairing, session, stores
│  └─ cmux-remote/          # the egui app (binary: cmux-remote)
└─ .github/                 # CI, issue and pull request templates, Dependabot
```

---

## Development

```bash
cargo build --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

CI runs the same checks on Ubuntu, runs `cargo deny`, and builds and tests on Arch Linux.
See [CONTRIBUTING.md](CONTRIBUTING.md) for the porting rule and the pull request process.

---

## Contributing

Issues and pull requests are welcome. The short version:

- One feature per pull request, with a small diff.
- Write the test first.
- Port behavior from the Swift source. Do not invent protocol behavior.
- Never paste cmux source code into this repository.
- Keep personal data (tailnet IPs, hostnames, emails) out of docs, tests, and fixtures.
- Bug reports should include relay log lines and the output of `cmux --version`.

Read [CONTRIBUTING.md](CONTRIBUTING.md) before you start. Please follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

---

## Security

Today, `cmux-proto` validates relay frames before use: diff ops are bounds-checked and applied
atomically, and base64 payloads are checked for canonical form and size. The rest of this list
is the design the client is being built to (M2 onward):

- The client only dials tailnet-shaped addresses (`100.64.0.0/10`, `*.ts.net`, localhost).
- The bearer token lives in the Secret Service, or in a `0600` file, and is redacted from
  logs and `Debug` output.
- Notifications never contain terminal contents.
- Inbound WebSocket messages are capped at 8 MiB, which admits the largest legal relay
  response.
- No telemetry, no analytics, no third-party network calls.

Report a vulnerability through the repository's **Security** tab, using GitHub private
vulnerability reporting, instead of filing a public issue. See [SECURITY.md](SECURITY.md).

---

## License

cmux Remote for Linux is released under the **MIT License**. See [`LICENSE`](LICENSE) and
[`NOTICE`](NOTICE).

### Relationship to cmux Remote (iOS)

This project is a Rust port of [cmux Remote](https://github.com/NewTurn2017/cmux-remote)
(MIT, Copyright (c) 2026 cmux Remote contributors), the iOS app and Mac relay by
NewTurn2017 and contributors. The wire protocol, the terminal behavior, and the design come
from that project, and some test fixtures are copied from it. The copyright line in
[`LICENSE`](LICENSE) is the same as upstream's because this is a port of MIT code. This is an
independent port, not an official cmux Remote release, and its authors do not endorse it.

### Relationship to cmux

[cmux](https://github.com/manaflow-ai/cmux) is copyright Manaflow, Inc. Its license file
puts most of it under GPL-3.0-or-later, with some parts under other terms. cmux Remote for
Linux is an independent network client. It does not include, link to, or modify any cmux
source code. It talks to `cmux-relay` over a documented HTTP and WebSocket protocol, and the
relay talks to cmux. The FSF's GPL FAQ describes programs that communicate over sockets at
arm's length as normally separate programs, and this project is distributed on that basis.

### Trademark notice

"cmux" is a name used by Manaflow, Inc. to identify their terminal product. This project
uses the name "cmux" only to describe the software it is built to work with. It is not
affiliated with, sponsored by, or endorsed by Manaflow, Inc. If you are from Manaflow and
would like the name changed, please open an issue and we will rename without argument.

---

## Acknowledgements

- The [cmux](https://github.com/manaflow-ai/cmux) team, for the terminal this app extends.
- The authors of [cmux Remote](https://github.com/NewTurn2017/cmux-remote) (NewTurn2017 and
  contributors), whose iOS app and relay this project ports.
- [Tailscale](https://tailscale.com), for the transport.
- [egui](https://github.com/emilk/egui) and eframe, for the GUI toolkit.
