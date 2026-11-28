# Relay protocol

This document describes the contract between a client and `cmux-relay`, as implemented at
upstream commit [`87bf21f`](https://github.com/NewTurn2017/cmux-remote/tree/87bf21f) of cmux Remote (version 1.1.4). It was written from the code,
not from older design notes. File references are to that Swift source tree. Relay 2.0.0 is not
verified against this document.

The relay runs on the Mac next to cmux, listens on port **4399**, and speaks to cmux over its
Unix socket. Clients reach it over Tailscale. The iOS app and this Linux app are both ordinary
clients, and any number of them can be paired at once.

## Transport

- Plain HTTP/1.1 and WebSocket. Tailscale (WireGuard) provides encryption and peer identity.
- Every HTTP request uses its own connection (`Connection: close`). Query strings are not
  supported on HTTP routes.
- The relay guards against browsers and DNS rebinding (`RequestOriginPolicy.swift`). The `Host`
  must be a name an attacker cannot point at the relay: an IPv4 or IPv6 literal, `localhost`,
  a `*.ts.net` name, or a single-label name. A request with an `Origin` header is allowed only
  when that origin matches the `Host`. Native clients send no `Origin`, and neither does this
  one.

The client has its own, stricter rule before connecting (port of
`ios/CmuxRemote/Network/EndpointPolicy.swift`). It only dials `localhost`, `127.0.0.1`, names
ending in `.ts.net`, and `100.64.0.0/10` IPv4 addresses. This is a check on the address string;
it cannot prove the route runs through Tailscale.

## HTTP routes

| Route | Auth | Response |
|---|---|---|
| `GET /v1/health` | none | `{"ok":true}` |
| `POST /v1/devices/me/register` | Tailscale identity of the caller | `{"device_id":"<64 hex>","token":"<64 hex>"}` |
| `GET /v1/devices/me` | bearer | `{"device_id":"…"}`; `401` means the pairing was removed |
| `GET /v1/state` | bearer | `{"snippets":[…],"default_fps":15}` |
| `POST /v1/devices/me/apns` | bearer | APNs registration (iOS only; this client never calls it) |
| `DELETE /v1/devices/me` | bearer | `204`; revokes this device |

### Pairing

`POST /v1/devices/me/register` takes no body. The relay asks Tailscale who the caller is
(`whois` on the source address) and accepts the request when:

- the caller's Tailscale login is the same as the Mac's, or
- the login is listed in `allow_login` in `~/.cmuxremote/relay.json`.

Pairing from a tagged node is not verified: such a node has no user login, so it does not match
the Mac's login. A denied request gets `403`. When the relay cannot reach Tailscale it answers `503` with
`{"error":"tailscale_identity_unavailable","retry_after_seconds":5}` and a `Retry-After: 5`
header. Clients clamp `Retry-After` to 1-60 seconds and use 5 when it is missing or invalid.

The device id is the hex SHA-256 of the caller's Tailscale node key. A token only works from the
node that registered it. Registering again from the same node replaces that node's token and
leaves every other device alone. The relay caches `whois` results, including failures, for five
seconds.

Bearer tokens travel in `Authorization: Bearer <token>`.

## WebSocket session

Connect to `ws://<host>:4399/v1/ws` with:

- `Authorization: Bearer <token>`, and
- `Sec-WebSocket-Protocol: cmuxremote.v1`. If the bearer header cannot be set, offer
  `bearer.<token>` as a second subprotocol instead.

The relay sends no application close codes. Before each connection attempt the iOS client checks
its credential with `GET /v1/devices/me` and maps a failure to its own internal codes: `4401`
(pairing removed), `4403` (registration denied), and `4500` (anything else). The Linux client
uses the same mapping.

### Hello

The first frame must be a hello, sent **within 100 ms** of the upgrade, or the relay closes the
socket. Its keys are camelCase:

```json
{"appVersion":"0.1.0","deviceId":"<device id>","protocolVersion":1}
```

### Frames

Every message is one unfragmented text frame holding one JSON object. The relay never sends ping,
pong, or close replies, so the client checks liveness itself with a cheap request such as
`host.capabilities`.

**Requests** use cmux's envelope, not JSON-RPC 2.0:

```json
{"id":"7","method":"surface.send_text","params":{"surface_id":"…","text":"ls"}}
```

`id` must be a string and `params` must be present (use `{}`). The relay sends **no reply** to a
request it cannot decode.

**Responses** carry the request id:

```json
{"id":"7","ok":true,"result":{}}
{"id":"7","ok":false,"error":{"code":"method_not_found","message":"…","data":{}}}
```

A response is a success when `ok` is absent or `true` and there is no `error`.

**Push frames** carry a `type` and no `id`; see below.

### Limits

- At most 64 outstanding requests per connection. The relay processes them one at a time, in
  order.
- The relay's outbound queue holds 2 MiB or 1,024 frames. Under backpressure it replaces a
  surface's queued terminal updates with the newest `screen.full`. When that is not enough, it
  closes the connection.
- The Linux client refuses inbound messages larger than 8 MiB
  (`cmux_proto::MAX_INBOUND_MESSAGE_BYTES`, enforced from M2). That admits the largest response
  the contract allows, a 4 MiB thumbnail, which is about 5.3 MiB (5.6 MB) of base64. Relay
  1.1.4 cannot send any message over its 2 MiB outbound queue (it closes the connection
  instead), so from that relay nothing over 2 MiB arrives.

## Methods

### Owned by the relay

| Method | Params | Result |
|---|---|---|
| `host.capabilities` | `{}` | `{"capabilities":["file.upload.v2","terminal.artifact.v1"]}`; the relay fork adds `terminal.history.v1` |
| `host.battery` | `{}` | `{"available","percent","state","is_charging","power_source"}`; every field after `available` may be `null` |
| `surface.subscribe` | `{"workspace_id","surface_id","fps","lines"}` | `{}`; the relay then pushes `screen.full`. The clients send `fps: 15` and `lines: 120`, as iOS does; relay 1.1.4 ignores `fps`, and `lines` defaults to 200 |
| `surface.unsubscribe` | `{"surface_id"}` | `{}` |
| `surface.read_text` | `{"workspace_id","surface_id","lines"}` | `{}`; the relay pushes an authoritative `screen.full`. Relay 1.1.4 reads only `surface_id`; the clients also send `workspace_id` and `lines` (the screen's row count, at least 120), as iOS does |
| `surface.read_history` | `{"workspace_id","surface_id","lines"}` | `{"surface_id","rows","cols","scrollback_rows"?,"truncated"}`, rows oldest first; plain text with no `scrollback_rows` when cmux's reply has no render grid. **Relay fork only** ([`davidbzyk/cmux-remote` PR #1](https://github.com/davidbzyk/cmux-remote/pull/1)); relay 1.1.4 answers `method_not_found`. `lines` is clamped to 1 to 2000, default 2000. See `crates/cmux-proto/src/history.rs` and `docs/specs/0008-terminal-history.md` |
| `file.upload.begin/chunk/commit/cancel` | see `crates/cmux-proto/src/upload.rs` | |
| `terminal.artifact.scan/stat/fetch/thumbnail` | see `crates/cmux-proto/src/artifact.rs` | |

Missing required params get an error with code `invalid_params`.

`is_charging` is true when `state` is `charging`, `charged`, or `finishing charge`.

### Passed through to cmux

`workspace.list`, `workspace.create`, `workspace.rename`, `workspace.select`, `workspace.close`,
`surface.list`, `surface.create`, `surface.close`, `surface.focus`, `surface.send_text`,
`surface.send_key`, and `notification.create`.

`surface.send_text` takes `{"workspace_id","surface_id","text"}` and `surface.send_key` takes
`{"workspace_id","surface_id","key"}`. `surface.send_key` needs cmux focus, so a client sends
`surface.focus` before every key. Two
clients typing at the same moment take focus from each other.

**Never call `events.stream`.** It switches the relay's shared cmux connection into push-only
mode for every client.

## Push frames

### `screen.full`

```json
{"type":"screen.full","surface_id":"…","rev":12,"rows":["…"],"cols":120,"rowsCount":40,
 "cursor":{"x":3,"y":39}}
```

Note the mixed key casing (`surface_id` next to `rowsCount`). A `screen.full` replaces the
client's screen. The relay sends one on subscribe, on `surface.read_text`, and whenever the row
or column count changes.

### `screen.diff`

```json
{"type":"screen.diff","surface_id":"…","rev":13,"ops":[
  {"op":"row","y":4,"text":"…"},{"op":"cursor","x":0,"y":5},{"op":"clear"}]}
```

`clear` blanks every row and keeps the row count. A `row` op past the end grows the screen.
Diffs never change geometry.

### `screen.checksum`

```json
{"type":"screen.checksum","surface_id":"…","rev":13,"hash":"c82d4c69d2206773"}
```

The hash is SHA-256 over each row's UTF-8 bytes followed by `0x0A`, then a single `0xFF` byte,
then the cursor `x` and `y` as little-endian 64-bit signed integers. It is the lowercase hex of
the first 8 digest bytes. A client whose own hash differs calls `surface.read_text` to resync.
The relay sends at most one checksum every five seconds per surface.

Test vectors:

| Rows | Cursor | Hash |
|---|---|---|
| `["a","b"]` | (0, 0) | `c82d4c69d2206773` |
| `[]` | (0, 0) | `35d00b1d70cd91cb` |
| `["\u001b[38;5;202mhot\u001b[0m","plain"]` | (1, 0) | `7326c9e46608aab3` |
| `["x"]` | (-1, -1) | `0488e194d680a50b` |

### `event`

```json
{"type":"event","category":"notification","name":"notification.created","payload":{…}}
```

Categories: `workspace`, `surface`, `notification`, `system`, `agent`, `hook`. Unknown
categories must be tolerated. The system event `cmux.reset` means the relay reconnected to cmux;
clients resubscribe their surfaces.

## Rows

Each row is a string of styled text: truecolor SGR sequences (`ESC[38;2;r;g;b;48;2;r;g;bm`),
the relay's private width marker `ESC[?2026;<col>;<width>;<count>z` before wide or
width-ambiguous runs, and a trailing `ESC[0m`. `crates/cmux-term` parses them.

## Keys

The `key` param of `surface.send_key` is modifiers in canonical order
(`ctrl`, `alt`, `shift`, `cmd`) and a key name, joined with `+`, for example `ctrl+c`. Named keys:
`enter`, `tab`, `esc`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`,
`backspace`, `delete`. Swift's `KeyEncoder` writes `pgup` and `pgdn`, but cmux 0.65.2 answers
those with "Unknown key", and it also rejects a page key with any modifier (verified live through
the relay on 2026-11-28).

## Open sequence

On every connect and reconnect, the iOS client:

1. sends the hello,
2. connects the remote-file features, which calls `host.capabilities`,
3. resubscribes the active surface (`surface.subscribe`, `surface.focus`, `surface.read_text`),
4. calls `workspace.list`, then `surface.list` for each workspace,
5. calls `host.battery`.

The Linux client runs the same steps in the same order. Step 2 goes through its
`RemoteFilesHook`, which is `NoRemoteFiles` until the remote-file features land in M6
(planned), so it does not call `host.capabilities` on open yet. Separately, the Linux client
sends `host.capabilities` every 30 s while the socket is open, as a liveness probe; a probe
that times out forces a reconnect. The terminal history view also calls `host.capabilities`
before its first `surface.read_history` on a socket, to learn whether the relay serves it, and
calls it again on the next read when that probe failed without an answer.

Reconnects back off 1, 2, 4, 8, 16, then 30 seconds. Before each attempt, the client checks its
credential with `GET /v1/devices/me`. Requests queued while disconnected are sent after the
reconnect. The Linux client first withdraws any whose call already ended (timed out after
10 s, dropped, or failed), so a request the caller gave up on never runs late; iOS sends
them all. Only queued requests are guaranteed withdrawn: a request whose write is already
under way when its call ends can still reach the relay. If that write fails, the request is
dropped instead of being queued again.

## Known relay limits

- **Focus contention.** `surface.send_key` needs cmux focus, so simultaneous typing from two
  devices steals focus back and forth.
- **No offline notifications on Linux.** The relay pushes APNs to iOS only. Linux clients see
  notifications while they are connected.
- **The 100 ms hello deadline** is tight on DERP-relayed Tailscale paths.
- **Plain-text terminal history** (verified live 2026-11-28, the relay fork on cmux 0.65.2).
  The fork reads history with one cmux `surface.read_text` call with `lines`; on cmux 0.65.2
  that reply has no render grid, so `surface.read_history` returns plain text with no ANSI
  attributes and a null `scrollback_rows`, and the history view is monochrome. Inside cmux,
  `lines: 2000` returned 2000 lines; the full 2000 through the relay is not verified. A
  full-screen app on the alternate screen has no scrollback, and the read returns only its
  viewport. See `docs/specs/0008-terminal-history.md`, Limits.
- **No mouse reporting.** The client never forwards the wheel as mouse sequences through
  `surface.send_text`. `surface.send_text` delivers an Esc as a separate write (verified live
  2026-11-28), so a full-screen app can read it as the Escape key; Claude Code stops its agent
  on Escape.
- **Large artifact fetches.** The relay reads up to 3 MiB per `terminal.artifact.fetch`, and the
  request has no length field. Any single response larger than the 2 MiB outbound queue closes
  the connection. So an artifact with more than about 1.5 MiB left after the requested offset
  cannot be fetched from relay 1.1.4, and neither can a thumbnail larger than about 1.5 MiB. The
  client treats a disconnect during such a request as a permanent failure for that artifact,
  not as something to retry.
