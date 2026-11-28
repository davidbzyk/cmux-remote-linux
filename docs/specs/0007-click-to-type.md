# 0007 Click the terminal to type

- **Goal**: a click on the ACTIVE terminal starts typing straight into it. A desktop user
  expects the terminal itself to take the keyboard, not only the LIVE field below it.
- **Swift source** (upstream commit `87bf21f`):
  - `ios/CmuxRemote/Terminal/TerminalView.swift:97-101`: `TerminalCanvas.onTapGesture`
    cancels a finished selection (`phase == .selected`) and does nothing else. A tap never
    raises the keyboard or changes the input mode.
  - `ios/CmuxRemote/Workspace/WorkspaceView.swift:627-641`: `toggleInputMode`. CMD to LIVE
    clears the draft and the live echo and moves focus to the LIVE field.
- **Behavior** (a desktop addition; iOS has no equivalent):
  - A click on the terminal canvas is a primary press and release that egui reports as a
    click: no drag past egui's threshold, not a long press that started a selection, and not
    on a selection handle. Those gestures keep their iOS behavior unchanged.
  - When no selection is shown, the click goes to the composer:
    - in CMD mode with an empty draft it runs the same switch as the CMD/LIVE chip
      (`toggleInputMode`): the live echo is cleared, the mode becomes LIVE, and the LIVE
      field takes focus;
    - in CMD mode with a draft it stays in CMD and focuses the CMD field, with the draft
      unchanged. A click never throws away typed text, and the chip's switch clears the
      draft;
    - in LIVE mode it only gives the LIVE field focus; the echo stays.
  - When a finished selection is shown, the click only dismisses it, as on iOS: the mode
    and the focus stay as they were.
  - The click does nothing while the LIVE field may not take keys: the drawer or the close
    dialog is open, or the screen is fading out. The drawer's scrim and the dialog's modal
    backdrop already take a click aimed at the terminal; the deck drops the click as well,
    and does not keep it for a later frame.
  - The terminal only reports the click; the deck applies it later in the same frame, after
    it takes a requested paste and before it draws the deck. The paste key's safety guard
    therefore holds as it does for the chip: a paste that answers in the frame after the
    switch goes into the draft, never to the LIVE terminal, and a paste that answers in the
    click's own frame is in the draft before the click is applied, so the click keeps CMD.
  - The press that starts a long press or a handle drag is swallowed: its release is no
    click. egui reports any press under 0.8 s and 6 points as a click, so a long press held
    still for 0.4 to 0.8 s is both. When the visible canvas is at least 44 points each way,
    a fresh selection would survive that release anyway: the release lands on the pressed
    cell, inside a 44-point handle hit frame, and a tap on a handle does nothing. The
    swallow is what protects a canvas shorter or narrower than 44 points, where no handle
    can be hit, and a long press whose selection is gone by the release (a new grid or
    surface drops it), whose release would otherwise be a click to type.
  - The CMD field and the CMD/LIVE chip behave as before.
- **Tests** (`tests/active.rs`, on the wired `--demo` app in compact and regular windows,
  unless noted):
  - a click in CMD mode with an empty draft leaves LIVE with the LIVE field focused, and the
    next typed character is sent;
  - a click in CMD mode with a draft keeps CMD and the draft and focuses the CMD field;
  - a click in LIVE mode keeps LIVE and gives the field focus back, and the echo stays;
  - a double click switches to LIVE on the first click and only keeps the focus on the
    second; a later click keeps the echo;
  - the chip from LIVE goes to CMD with no bounce back to LIVE, and a click on the CMD field
    with an empty draft stays in CMD with that field focused;
  - a short mouse drag and a long-press drag, from CMD and from LIVE, change neither the mode
    nor the focus;
  - a long press held still for 0.75 s selects, from CMD and from LIVE, and changes neither
    the mode nor the focus. It does not fail without the swallow, for the handle reason
    above;
  - a long press whose selection a new grid drops before the release changes neither the
    mode nor the focus (plain shell, which runs nothing);
  - a click that dismisses a selection, from CMD and from LIVE, changes neither the mode nor
    the focus;
  - a click on a selection handle keeps the selection, the mode and the focus (compact);
  - the drawer's scrim (regular) and the close dialog's backdrop take a click aimed at the
    terminal, and nothing changes;
  - a paste that answers in the frame after a click goes into the draft and sends nothing,
    and a paste in the click's own frame keeps CMD and the draft (plain shell);
  - `tests/terminal.rs`: a long press held still on a canvas 40 points tall keeps its
    selection and reports no click;
  - `views::accessory`: a click is dropped, not kept for later, when the deck may not take
    keys or is not interactive; with a draft it keeps CMD and focuses the CMD field; with
    none it switches to LIVE;
  - `views::active`: a click is dropped while the close dialog is open and is not applied
    after the dialog closes.
- **Out of scope**: a focus ring on the terminal itself; mouse reporting to the remote
  program.
