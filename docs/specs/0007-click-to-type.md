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
    dialog is open, or the screen is fading out.
  - The terminal only reports the click; the deck applies it later in the same frame, at the
    point where it applies the chip's click, after it takes a requested paste. The paste key's
    safety guard therefore holds as it does for the chip: a paste that answers in the frame
    after the switch goes into the draft, never to the LIVE terminal.
  - The CMD field and the CMD/LIVE chip behave as before.
- **Tests** (`tests/active.rs`, on the wired `--demo` app unless noted):
  - a click in CMD mode with an empty draft, compact and regular, leaves LIVE with the LIVE
    field focused, and the next typed character is sent;
  - a click in CMD mode with a draft, compact and regular, keeps CMD and the draft and
    focuses the CMD field;
  - a click in LIVE mode keeps LIVE and gives the field focus back;
  - a long-press drag selects, and a short mouse drag does nothing, without changing the mode
    or focusing the LIVE field;
  - a click that dismisses a selection changes neither the mode nor the focus;
  - a click while the drawer is open changes nothing (the drawer's sheet takes it);
  - a paste that answers in the frame after a click goes into the draft and sends nothing
    (plain shell, which runs nothing);
  - `views::accessory`: a click is dropped when the deck may not take keys, and is not kept
    for a later frame; with a draft it keeps CMD and focuses the CMD field; with none it
    switches to LIVE.
- **Out of scope**: a focus ring on the terminal itself; mouse reporting to the remote
  program.
