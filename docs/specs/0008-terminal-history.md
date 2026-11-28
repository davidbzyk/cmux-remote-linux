# 0008 Terminal history

- **Goal**: scroll back past the top of the ACTIVE terminal. iOS shows only the rows the relay
  mirrors, the screen plus a little; on a desktop people expect to scroll up through output
  that has already gone by.
- **Swift source** (upstream commit `87bf21f`): none. This is a desktop addition. The relay
  method it uses, `surface.read_history`, exists only on the relay fork
  ([`davidbzyk/cmux-remote` PR #1](https://github.com/davidbzyk/cmux-remote/pull/1), merged as
  `c5d1547`). Stock relay 1.1.4 does not have it. The parts that do follow Swift:
  - `ios/CmuxRemote/Stores/RemoteFileFeatureCoordinator.swift:43-54`: capabilities come from
    `host.capabilities`, and an answer that comes back after the socket changed is dropped
    (Swift's `hostGeneration` check). Swift reads any failed call, a lost connection included,
    as no capabilities; here only an answer without the capability, or `method_not_found`,
    turns history off (see Support);
  - `ios/CmuxRemote/Terminal/TerminalView.swift`: the history is drawn by the same canvas
    code, with the same font, colors and scanlines.
- **Contract** (`cmux_proto::history`):
  - request `{"workspace_id","surface_id","lines"}`, where `lines` is clamped to 1 to 2000 and
    defaults to 2000. The client always sends 2000;
  - result `{"surface_id","rows","cols","scrollback_rows"?,"truncated"}`, with the rows oldest
    first. The rows are ANSI-encoded, like `screen.full` rows, only when cmux's reply carries
    a render grid; otherwise they are plain text and `scrollback_rows` is absent (see Limits).
    `truncated` means rows were cut from the oldest end. `Debug` prints the row count only;
  - capability `terminal.history.v1`. An older relay answers `method_not_found`.
- **Behavior**:
  - **Support** (`SurfaceStore::read_history`). While support is unknown, a read first asks
    `host.capabilities`. An answer without `terminal.history.v1`, or `method_not_found` from
    that call or from the read itself, records the relay as unsupported, and later reads on
    the socket are not sent. Any other failure of the probe (a refusal such as `offline` or
    `rate_limited`, a malformed answer, a timeout, a lost connection) fails that read with its
    code, is logged by kind, and leaves support unknown, so the next read asks again. A
    resubscribe, after a reconnect or a `cmux.reset` event, and a reset on disconnect forget
    the support, because the socket may now reach a relay restarted with another build. A read
    that started before one of those still returns, but what it learned is not recorded. The
    probe is lazy, on the first read, and not part of the open sequence, which keeps the open
    sequence and the liveness probe as they are.
  - **Safety guards.** The result is validated on decode: `cols` at least 1, and
    `scrollback_rows` absent or from 0 to the row count. A refused result fails as
    `unexpected result`. At most `diff::MAX_ROWS` rows are kept, the newest, with `truncated`
    set and `scrollback_rows` recounted. A reply naming another surface is refused. A failure
    carries the relay's error code or the failure kind, never payload text.
  - **Entering.** A plain wheel or touchpad scroll up, while the live terminal is already at
    its top, reads the shown surface's history once. A wheel with Ctrl, Cmd, Shift or Alt
    (zoom, horizontal scroll) never does. When the relay is known not to serve history,
    nothing is read, and the wheel behaves exactly as before. While a read is out, the live
    terminal stays, and a "LOADING HISTORY" pill shows only when support is already known.
    Each read has an id, and only the answer to the read the view is waiting for counts. The
    rows are parsed with the `cmux-term` ANSI parser, and the history grid has no cursor.
  - **Scrollback or not.** The answer shows when it holds rows beyond the live terminal's:
    when `truncated` is set, when `scrollback_rows` is more than 0, or, when the answer has no
    `scrollback_rows` (plain text), when it has more rows than the live grid. `scrollback_rows`
    of 0, or a plain answer with no more rows than the live grid, means no scrollback, as for
    a full-screen app on the alternate screen. The terminal stays live, and the status line
    says "No scrollback for this terminal". A plain answer that arrives before the store's
    screen is the read surface's (the blank grid a switch leaves until the first snapshot)
    cannot be compared: the terminal stays live with no message, and nothing holds the surface
    back.
  - **Retry cooldown** (`HISTORY_RETRY_COOLDOWN`, 5 s). After a failed read, that surface is
    not read again until 5 s have passed since the read was asked for. After a read that found
    no scrollback, it also needs new output (a new revision). Each wheel tick at the top asks
    for history and a full-screen app redraws often, so without the cooldown every tick would
    read again. Another surface is not held back.
  - **The history view.** The history replaces the live terminal in the same viewport. It
    opens at its bottom (a new scroll area for each read) and scrolls both ways, and Ctrl+wheel
    zoom still works. A HISTORY pill at the top of the viewport holds a Back to live control,
    drawn with the `HISTORY_*` theme tokens. When rows were cut from the oldest end, the pill
    reads "HISTORY: OLDEST ROWS CUT".
  - **Back to live.** Any of these returns to the live terminal, scrolled to its bottom: a
    wheel down with the history already at its bottom, Back to live, Esc, End while the CMD
    field does not have focus, a click on the history, any input sent to the terminal (typed
    text, a deck key, OK, a submit), the CMD/LIVE switch, the scroll-to-bottom button, or a
    surface change. A click also counts as a click to type (spec 0007). Esc and that End are
    consumed, never sent to the Mac, so an Esc meant for the history cannot reach a
    full-screen app. End with the CMD field focused is left to the field, where it moves the
    caret, and history stays. The live terminal jumps to its bottom rather than animating,
    since a wheel still settling would cancel the animation. Typing into the CMD draft does
    not leave history, since nothing is sent yet. A subscription that returns while history
    shows pins the live terminal to its bottom for the return and leaves the history alone.
  - **History never outlives its surface.** When no surface is shown any more (a switch to a
    workspace with no surfaces, or a close of the shown surface with nothing to fall back to),
    the history view, any read in flight and the history message all end. The history grid is
    drawn only while it belongs to the active surface.
  - **The live subscription keeps running** while history is shown. The history read never
    sends `surface.focus`.
  - **Failure.** A failed read leaves the terminal live, and the status line says
    "Couldn't load history (<code>)". The status line shows a subscription error first, then a
    composer error, then an input-status error, then the history message, then a plain input
    status such as "Sent ls"; the text and its error flag always come from the same source.
    The next read or send clears the message. An answer to a read that was left, replaced or
    asked for before ACTIVE appeared again is dropped.
  - **Demo mode** lists only `terminal.history.v1` among the capabilities and answers the
    read with 40 numbered scrollback rows above each demo screen. Swift's demo also lists the
    upload and artifact capabilities; they wait for M6's file fixtures, since listing them now
    would send demo paths to empty replies.
- **Limits** (verified live 2026-11-28 through the relay fork on cmux 0.65.2):
  - the fork reads history with one cmux `surface.read_text` call with `lines`. On cmux
    0.65.2 that reply has no render grid, so the fork takes its plain-text branch: history
    arrives as plain text with no ANSI attributes, and `scrollback_rows` is null. Colors
    survive only when cmux's reply carries a render grid; on 0.65.2 history is monochrome;
  - inside cmux, `surface.read_text` with `lines: 2000` returned 2000 lines. The full 2000
    through the relay is not verified;
  - the live `screen.full` frame is viewport-sized: 54 rows on the measured Mac for any
    `lines` value, which is why history needs its own method;
  - 10 of 12 surfaces on the measured Mac were full-screen apps on the alternate screen with
    mouse tracking on. For them `read_history` returns only the viewport, the same rows as
    live. That is the no-scrollback case above;
  - the wheel is never forwarded to the Mac as mouse reporting (SGR sequences through
    `surface.send_text`). `surface.send_text` delivers an Esc as a separate write, so a
    full-screen app can read it as the Escape key; Claude Code stops its agent on Escape;
  - history is read once on entry, not refreshed while shown.
- **Tests**:
  - `cmux-proto`: clamping, request encoding, result decoding with and without
    `scrollback_rows`, required fields, the wire validation of `cols` and `scrollback_rows`,
    the capability check, and redacted `Debug`;
  - `cmux-client` (`stores::history_tests`): support from `host.capabilities`; unsupported on
    a missing capability or `method_not_found` from the probe or the read; a refused,
    malformed or lost probe leaves support unknown and the next read asks again; a failed read
    keeps support; the row cap; a wrong shape, impossible geometry or another surface; the
    reset on resubscribe and on disconnect; a read from before a reconnect records nothing.
    `session_tests`: a `cmux.reset` event forgets the support. `demo::tests`: the demo lists
    only the history capability, and its history. `testing::tests`: the fake relay requires
    both ids;
  - `cmux-remote` (`active_state`): reading, showing without a cursor, unsupported, failures
    and their cooldown, the scrollback count, plain answers with the new-output and cooldown
    rules, a plain answer before the surface's screen arrives, truncated answers, read ids
    (a second read of the same surface, a surface switch while loading, an earlier
    appearance), history ending with its surface (a switch to an empty workspace while showing
    or loading, a close with no fallback, a stale close), the active-surface guard, a finished
    subscription keeping history, the status precedence, every way back to live, the loading
    flag, and redacted `Debug`. `wiring::active`: a read that panics fails as `stopped`;
  - `tests/active.rs`: on the plain shell, a wheel up at the top reads once and an
    unsupported relay gets no read; a wheel with Ctrl, Shift, Alt, Cmd or Mac Cmd never reads,
    and a plain wheel up after it does; the wheel is never sent to the Mac (entering, inside
    history, leaving at the bottom, with Ctrl); a wheel down short of the bottom stays in
    history; a failed read stays live with its message; a plain read with no more rows than
    the live grid stays live with the note, and the cooldown and the new-output rule each
    hold a read back alone; the pill flags a truncated history; Esc and End from the LIVE
    field return without sending; with the CMD field focused, Esc returns without sending and
    End moves the caret and keeps history; typing into the CMD field keeps history and sends
    nothing. On the wired demo app: scrolling up past the top shows rows the live terminal
    lacks, and Back to live returns to the live bottom; the wheel scrolls within history
    before a wheel down at its bottom returns, at the live bottom in the first live frame;
    typing into LIVE returns and is sent; a click returns and switches to LIVE.
- **Out of scope** (planned follow-ups): selecting and copying text in the history view,
  which needs the selection controller split from the live grid's epochs; refreshing the
  history while it is shown; and a history snapshot test.
