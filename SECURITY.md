# Security Policy

cmux Remote for Linux gives a desktop app access to the terminals on your Mac, so a
security bug here can have a large blast radius. Please report problems privately.

## Reporting a vulnerability

Use GitHub private vulnerability reporting:

1. Open the repository's **Security** tab.
2. Choose **Report a vulnerability**.
3. Describe the problem, the version or commit, and how to reproduce it.

Direct link: <https://github.com/davidbzyk/cmux-remote-linux/security/advisories/new>

Do not open a public issue for a security problem. A working proof of concept helps but is
not required.

What to expect:

- We aim to acknowledge your report within 7 days.
- We aim to ship a fix or a mitigation within 30 days of the report.
- We coordinate disclosure with you. Reporters who follow this process are credited in the
  release notes and the published advisory, unless they ask to stay anonymous.

## Supported versions

| Version | Supported |
|---|---|
| `main` | Yes |
| Tagged releases | None yet. The first release will be listed here. |

The project is pre-alpha. Until the first release, only the `main` branch receives fixes.

## Scope

In scope:

- The crates in this repository: `cmux-proto`, `cmux-term`, `cmux-client`, `cmux-remote`.
- Handling of the wire protocol: HTTP and WebSocket framing, envelopes, push frames, diff ops,
  base64 payloads, upload and artifact contracts.
- Credential storage: the bearer token and device id, in the Secret Service or the fallback file.
- Packaging: the `.desktop` file, the AUR `PKGBUILD`, the `.deb`, and the release workflow
  (once they exist).

Out of scope. Please report these to the projects that own them:

- [cmux](https://github.com/manaflow-ai/cmux) itself.
- `cmux-relay`, the Mac daemon. It lives in the Swift repository this project ports from
  ([NewTurn2017/cmux-remote](https://github.com/NewTurn2017/cmux-remote) and its forks).
- Tailscale and WireGuard.
- egui, eframe, and other upstream Rust crates. If the problem is in how we use a crate,
  it is in scope.
- Linux, Wayland compositor, desktop environment, and other OS bugs.

## What counts as a vulnerability here

Any of these is worth reporting:

- The bearer token leaking through logs, `Debug` output, crash reports, the clipboard, or
  notifications.
- The client connecting to a host that is not on a tailnet, or following a redirect or
  hostname trick into one.
- Terminal contents leaking into a desktop notification or a log line.
- Memory exhaustion or a crash caused by crafted relay frames: oversized rows, out-of-range
  diff ops, huge or malformed base64 payloads.
- Uploading a file the user did not pick.
- Credential files created with permissions looser than `0600`, or credentials surviving
  after the relay host changes or the device is unpaired.
- Anything that lets one paired device read from or send to a workspace it was not
  authorized for, if the cause is in this client.

## Security design

These are the rules the code is written to. Each one is covered by a test when it lands.

In place today:

- `#![forbid(unsafe_code)]` is set across the workspace.
- `cargo deny check` runs in CI for known advisories, yanked crates, licenses, and sources.
- Diff ops are validated before any is applied. A crafted frame cannot grow a screen past
  10,000 rows, and `screen.full` frames with impossible geometry are rejected.
- Base64 payloads are checked for canonical form and against their size limit before use.

Planned (M2 onward; not built yet):

- The bearer token and device id live in the Secret Service (through the `keyring` crate).
  If no Secret Service is available, they live in a `0600` file under
  `$XDG_STATE_HOME/cmux-remote/`. The token is redacted in `Debug` output and in logs.
- The client only dials tailnet-shaped addresses: `100.64.0.0/10` IPs, `*.ts.net` names,
  and `localhost` or `127.0.0.1` for development (a port of the iOS `EndpointPolicy`).
  Plain `ws://` relies on WireGuard for encryption. The check is on the address, so it
  cannot prove the route runs through Tailscale.
- The client sends no `Origin` header.
- Inbound WebSocket messages are capped at 8 MiB before parsing.
- There is no telemetry and no third-party network call.
