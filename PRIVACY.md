# Privacy

_Last updated: 2026-11-28_

cmux Remote for Linux is a desktop client for [cmux](https://github.com/manaflow-ai/cmux)
running on your own Mac, reached over your own Tailscale network. The project is pre-alpha
and open source under the MIT license.

**Status:** the desktop client is not built yet. This page describes how it is designed to
behave. Each statement becomes a tested guarantee when the feature lands; see the roadmap in
the README.

## Summary

The app does not collect, send, or share any data with the developers or any third party.
There is no telemetry, no analytics, no crash reporting, and no third-party network call.
The only network peer is your own relay.

## What the app stores on your computer

This describes the planned layout. The paths follow the XDG base directory rules.

| Item | Where | Purpose |
|---|---|---|
| Relay host and port, preferences | `$XDG_CONFIG_HOME/cmux-remote/config.toml` | Address of your own relay and UI settings |
| Bearer token and device id | Secret Service (through the `keyring` crate) | Authenticates this computer to your relay |
| Bearer token and device id, fallback | A `0600` file in `$XDG_STATE_HOME/cmux-remote/` | Used only when no Secret Service is available |
| Cache | `$XDG_CACHE_HOME/cmux-remote/` | Data the app can rebuild |

When `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, or `XDG_CACHE_HOME` is unset, the usual defaults
apply (`~/.config`, `~/.local/state`, `~/.cache`).

Your relay issues the bearer token and device id when you pair. The developers never see
them. The app wipes both when you change the relay host. Unpairing calls
`DELETE /v1/devices/me` on the relay and then removes them.

## What the app sends over the network

- HTTP requests to your relay, such as `POST /v1/devices/me/register` when you pair and
  `DELETE /v1/devices/me` when you unpair.
- A WebSocket to `ws://<your-relay-host>:4399/v1/ws` that carries screen subscriptions, key
  events, and the text you type, the same things you would type at the Mac.

These connections end at the `cmux-relay` process on the Mac you configured. They do not
pass through any server run by the developers. The relay is reached over plain HTTP and
WebSocket because Tailscale's WireGuard tunnel provides the encryption. The client only
dials tailnet-shaped addresses (`100.64.0.0/10` IPs, `*.ts.net` names, and localhost).

## Notifications

The app shows desktop notifications through D-Bus when cmux sends an event. A notification
shows only the title and body that cmux sent. It never contains terminal rows.
Notifications arrive only while the app is running.

## Uploads

When you pick or drop files to attach, the app sends them to the relay in chunks. The relay
saves them on the Mac under `~/Downloads/cmux-remote/`. Nothing is uploaded unless you pick
the files.

## Logs

Logs never contain the bearer token or terminal rows.

## What the app does not do

- No analytics, telemetry, crash reporting, or usage statistics.
- No advertising SDKs or advertising identifiers.
- No third-party service integrations.
- No background data collection.

## Open source

You can read the source and check any claim here. If this policy changes, the new version is
published in this repository.

## Contact

For security reports, see [SECURITY.md](SECURITY.md). For privacy questions, open an issue.
