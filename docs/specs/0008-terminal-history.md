# 0008 Terminal history

- **Goal**: scroll back past the top of the ACTIVE terminal. iOS shows only the rows the relay
  mirrors, the screen plus a little; on a desktop people expect to scroll up through output
  that has already gone by.
- **Swift source** (upstream commit `87bf21f`): none. This is a desktop addition. The relay
  method it uses, `surface.read_history`, exists only on Dave's relay fork
  (`davidbzyk/cmux-remote`, PR #1, merged as `c5d1547`). Stock relay 1.1.4 does not have it.
  The parts that do follow Swift:
  - `ios/CmuxRemote/RemoteFiles/RemoteFileFeatureCoordinator.swift:43-54`: capabilities come
    from `host.capabilities`, and a failed call counts as no capabilities;
  - `ios/CmuxRemote/Terminal/TerminalView.swift`: the history is drawn by the same canvas
    code, with the same font, colors and scanlines.
- **Contract** (`cmux_proto::history`):
  - request `{"workspace_id","surface_id","lines"}`, where `lines` is clamped to 1 to 2000 and
    defaults to 2000. The client always sends 2000;
  - result `{"surface_id","rows","cols","scrollback_rows"?,"truncated"}`, with the rows oldest
    first and ANSI-encoded like `screen.full` rows. `Debug` prints the row count only;
  - capability `terminal.history.v1`. An older relay answers `method_not_found`.
- **Behavior**:
  - **Support** (`SurfaceStore::read_history`). The first read on a socket asks
    `host.capabilities`. When `terminal.history.v1` is missing, or the call is refused or
    malformed, the relay is recorded as unsupported and never asked again on that socket. A
    `method_not_found` from the read itself does the same. A lost connection leaves support
    unknown. A resubscribe, after a reconnect or a `cmux.reset` event, forgets it, because
    the socket may now reach a relay restarted with another build. The capability probe is lazy, on the first read, and
    not part of the open sequence, which keeps the open sequence and the liveness probe as
    they are.
  - **Safety guards.** At most `diff::MAX_ROWS` rows are kept, the newest, with `truncated`
    set and `scrollback_rows` recounted. A reply naming another surface is refused. A
    failure carries the relay's error code or the failure kind, never payload text.
  - **Entering.** A plain wheel or touchpad scroll up, while the live terminal is already at
    its top, reads the shown surface's history once. Ctrl, Cmd and Shift wheels (zoom and
    horizontal scroll) never do. When the relay is known not to serve history, nothing is
    read, and the wheel behaves exactly as before. While a read is out, the live terminal
    stays, and a "LOADING HISTORY" pill shows only when support is already known. The rows
    are parsed with the `cmux-term` ANSI parser, so colors and attributes survive, and the
    history grid has no cursor.
  - **No scrollback.** When the read has no more rows than the live grid, the surface has no
    scrollback: it is usually a full-screen app on the alternate screen. The terminal stays
    live, and the status line says "No scrollback for this terminal". That surface is not
    read again until it has new output *and* 5 s have passed since the read
    (`NO_SCROLLBACK_COOLDOWN`). A full-screen app redraws often, and without the cooldown
    every wheel tick at the top would read it again.
  - **The history view.** The history replaces the live terminal in the same viewport. It
    opens at its bottom (a new scroll area for each read) and scrolls both ways, and Ctrl+wheel
    zoom still works. A HISTORY pill at the top of the viewport holds a Back to live control,
    drawn with the `HISTORY_*` theme tokens.
  - **Back to live.** Any of these returns to the live terminal, scrolled to its bottom: a
    wheel down with the history already at its bottom, Back to live, Esc or End, a click on
    the history, any input sent to the terminal (typed text, a deck key, OK, a submit), the
    CMD/LIVE switch, the scroll-to-bottom button, or a surface change. A click also counts as
    a click to type (spec 0007). Esc and End are consumed, never sent to the Mac, so an Esc
    meant for the history cannot interrupt a full-screen app. The live terminal jumps to its
    bottom rather than animating, since a wheel still settling would cancel the animation.
    Typing into the CMD draft does not leave history, since nothing is sent yet.
  - **The live subscription keeps running** while history is shown. No call that changes
    focus is made: reading history never sends `surface.focus`.
  - **Failure.** A failed read leaves the terminal live, and the status line says
    "Couldn't load history (<code>)". The status line shows a subscription error first, then
    the history message, then a composer error, then the input status. The next read or send
    clears the message. A late answer, for a read that was left or for another surface, is
    dropped, and so is one that arrives after ACTIVE appeared again.
  - **Demo mode** lists Swift's demo capabilities plus `terminal.history.v1` and answers the
    read with 40 numbered scrollback rows above each demo screen.
- **Limits** (measured live 2026-11-28, Dave's relay fork on cmux 0.65.2):
  - cmux's `terminal.replay` carries at most 240 scrollback rows, so a result has at most 240
    rows plus the viewport. Sending `lines: 2000` is fine, but the UI never promises 2000;
  - 10 of 12 surfaces on the measured Mac were full-screen apps on the alternate screen with
    mouse tracking on. For them the relay reports no history rows, and `read_history`
    returns only the viewport, the same rows as live. That is the no-scrollback case above;
  - the wheel is never forwarded to the Mac as mouse reporting (SGR sequences through
    `surface.send_text`). cmux delivers the Esc of such a sequence as a separate write, which
    a full-screen app can read as the Escape key, and that interrupts a Claude Code agent;
  - history is read once on entry, not refreshed while shown.
- **Tests**:
  - `cmux-proto`: clamping, request encoding, result decoding with and without
    `scrollback_rows`, required fields, the capability check, and redacted `Debug`;
  - `cmux-client` (`stores::history_tests`): support from `host.capabilities`, unsupported on
    a missing capability, a refused probe or `method_not_found`, a failure keeps support, a
    lost connection leaves it unknown, the row cap, a wrong shape or surface, and the reset on
    resubscribe. `demo::tests`: the demo capabilities and history. `testing::tests`: the fake
    relay requires both ids;
  - `cmux-remote` (`active_state`): reading, showing without a cursor, unsupported, failures,
    no scrollback with its new-output and cooldown rules, late answers, every way back to
    live, the loading flag, and redacted `Debug`. `wiring::active`: a read that panics fails
    as `stopped`;
  - `tests/active.rs`: on the plain shell, a wheel up at the top reads once and an
    unsupported relay gets no read; only a plain wheel up reads; a failed read stays live with
    its message; a read with no more rows than the live grid stays live with the note and
    does not read again. On the wired demo app: scrolling up past the top shows rows the live
    terminal lacks, and Back to live returns to the live bottom; scrolling down past the
    history's bottom returns to the live bottom; Esc and End return without sending, from the
    LIVE field; typing returns and is sent; a click returns and switches to LIVE.
- **Out of scope** (scheduled follow-ups): selecting and copying text in the history view,
  which needs the selection controller split from the live grid's epochs; refreshing the
  history while it is shown; and a history snapshot test.
