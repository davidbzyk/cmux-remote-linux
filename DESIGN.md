# cmux Remote for Linux Design System

## 1. Atmosphere and identity

cmux Remote for Linux is a dense, calm terminal control surface. It keeps the look of the iOS
app: the Tokyo Night command deck, where terminal content stays visually dominant and the
controls read as compact keycaps layered above it.

The iOS app's `ios/CmuxRemote/UI/CmuxTheme.swift` is the source of truth for the main color
table below. Tokens that come from elsewhere (other Swift views, UIKit's system colors, or
measurements) say where in their own tables. The `theme` module holds them all (milestone M3).

## 2. Color

| Role | Rust token | Value | Usage |
|---|---|---:|---|
| Canvas | `theme::CANVAS` | `#1A1B26` | App background |
| Terminal | `theme::TERMINAL` | `#16161E` | Terminal panel, the deepest surface |
| Terminal viewport background | `theme::TERMINAL_VIEWPORT_BG` | `#000000` | Fill behind the terminal canvas |
| Surface | `theme::SURFACE` | `#24283B` | Primary panels and cards |
| Raised surface | `theme::SURFACE_RAISED` | `#292E42` | Keycaps, hover, selection |
| Sunken surface | `theme::SURFACE_SUNKEN` | `#1F2335` | Inputs and inset panels |
| Primary text | `theme::INK` | `#C0CAF5` | Controls and labels |
| Secondary text | `theme::INK_DIM` | `#A9B1D6` | Secondary foreground |
| Terminal text | `theme::TERMINAL_TEXT` | `#F1F2F8` | Unstyled terminal output |
| Muted text | `theme::MUTED` | `#565F89` | Comments, secondary labels |
| Muted separator | `theme::MUTED_DIM` | `#414868` | Separators |
| Divider | `theme::DIVIDER` | `#3B4261` | Hairline borders |
| Border | `theme::BORDER` | `#545C7E` | Stronger borders |
| Accent blue | `theme::ACCENT_BLUE` | `#7AA2F7` | Primary action, selection control |
| Accent cyan | `theme::ACCENT_CYAN` | `#7DCFFF` | ANSI and informational accent |
| Accent teal | `theme::ACCENT_TEAL` | `#1ABC9C` | Informational accent |
| Accent green | `theme::ACCENT_GREEN` | `#9ECE6A` | Focus, submit, success, online |
| Accent yellow | `theme::ACCENT_YELLOW` | `#E0AF68` | Demo and warning states |
| Accent orange | `theme::ACCENT_ORANGE` | `#FF9E64` | Accent |
| Accent red | `theme::ACCENT_RED` | `#F7768E` | Errors, destructive states |
| Accent magenta | `theme::ACCENT_MAGENTA` | `#BB9AF7` | Accent |
| Accent purple | `theme::ACCENT_PURPLE` | `#9D7CD8` | Accent |
| Selection fill | `theme::TERMINAL_SELECTION_FILL` | `#7AA2F7` at 38% | Terminal selection background |
| Selection outline | `theme::TERMINAL_SELECTION_OUTLINE` | `#F1F2F8` at 92% | Non-color cue so selection reads on any ANSI background |
| Selection control | `theme::TERMINAL_SELECTION_CONTROL` | Accent blue | Selection handles and controls |
| Soft shadow | `theme::SOFT_SHADOW` | `#000000` at 45% | Cards |
| Hard shadow | `theme::HARD_SHADOW` | `#000000` at 70% | Floating overlays |

### Colors from other Swift files

| Role | Rust token | Value | Source |
|---|---|---:|---|
| Danger border | `theme::DANGER_BORDER` | Accent red at 45% | `SettingsView.swift:177`, the UNPAIR THIS DEVICE border |
| Error border | `theme::ERROR_BORDER` | Accent red at 50% | `WorkspaceListView.swift:64`, the action error banner |
| Terminal cursor | `theme::TERMINAL_CURSOR` | Accent green at 85% | `TerminalView.swift:334`, the cursor block |
| Scanline | `theme::TERMINAL_SCANLINE` | `#000000` at 11.46% | `UI/CmuxShaders.metal:13-30` with the defaults at `UI/CmuxTheme.swift:202`: the mean darkness of the 18% sine band over the darkened half of each 5 pt cycle, 0.18 × 2/π |
| Command placeholder | `theme::INK_PLACEHOLDER` | Primary text at 65% | `WorkspaceView.swift:385`, "type a command…" |
| New-surface border | `theme::ACCENT_GREEN_BORDER` | Accent green at 75% | `WorkspaceView.swift:1032`, the `new` chip |
| Battery badge | `theme::BATTERY_BADGE_FILL` | Raised surface at 72% | `WorkspaceView.swift:1079`, the header battery badge |

### iOS system colors

The system controls that iOS draws itself (alerts, the action sheet, the sheet title, the
switch, the stepper, and text field placeholders) use the iOS dark appearance values, since
the design is always dark. None of these come from `CmuxTheme.swift`: they are UIKit's
dark-appearance colors, which Apple does not publish as numbers. The values are the ones
widely reproduced from UIKit (for example in Flutter's `CupertinoColors`), and none was
measured from a capture unless the row says so.

| Role | Rust token | Value | Usage |
|---|---|---:|---|
| Label | `theme::SYSTEM_LABEL` | `#FFFFFF` | Alert and sheet titles, stepper glyphs |
| Secondary label | `theme::SYSTEM_SECONDARY_LABEL` | `#EBEBF5` at 60% | Action sheet title and message |
| Tertiary label | `theme::SYSTEM_TERTIARY_LABEL` | `#EBEBF5` at 30% | Disabled stepper glyphs, the sheet grabber |
| Placeholder | `theme::SYSTEM_PLACEHOLDER` | `#EBEBF5` at 30% | Text field placeholders |
| Blue | `theme::SYSTEM_BLUE` | `#0A84FF` | Alert and Cancel buttons |
| Red | `theme::SYSTEM_RED` | `#FF453A` | Destructive action sheet button |
| Gray | `theme::SYSTEM_GRAY` | `#8E8E93` | Pull to refresh spinner |
| Separator | `theme::SYSTEM_SEPARATOR` | `#545458` at 60% | Dialog hairlines, the stepper divider. Approximation of `UIColor.separator` (dark), not verified |
| Fill | `theme::SYSTEM_FILL` | `#787880` at 36% | Switch track when off |
| Quaternary fill | `theme::SYSTEM_QUATERNARY_FILL` | `#767680` at 18% | Stepper capsule, pressed dialog buttons |
| Alert fill | `theme::SYSTEM_ALERT_FILL` | `#2C2C2E` | Alert and action sheet groups (opaque; egui has no blur) |
| Alert field fill | `theme::SYSTEM_FIELD_FILL` | `#1C1C1E` | Text field inside an alert |
| Backdrop | `theme::BACKDROP` | `#000000` at 40% | Dimming behind alerts, sheets, and the action sheet. UIKit's dimming view, approximate |
| Switch knob | `theme::TOGGLE_KNOB` | `#FFFFFF` | The iOS switch knob |

The palette follows Tokyo Night Storm, with `CANVAS` and `TERMINAL` taken from the darker
Night variant. The legacy aliases in the Swift file (`card`, `glass`, `selectedGlass`,
`terminalPanel`, `terminalChip`, `terminalMuted`, `terminalAccent`, `danger`) are not ported.
Use the semantic names above.

### Shape and type tokens

| Token | Value | Source |
|---|---:|---|
| `theme::KEYCAP_RADIUS` | 6 | `CmuxTheme.swift:186`, keycaps and chips |
| `theme::ROW_RADIUS` | 8 | `WorkspaceListView.swift:61`, `:187`, `:341`: the error banner, the filter bar, and the cards; also the tab highlight |
| `theme::SECTION_RADIUS` | 10 | `SettingsView.swift:197`, Settings sections |
| `theme::PANEL_RADIUS` | 12 | `CmuxTheme.swift:115`, the `cmuxHairline` default |
| `theme::STEP_RADIUS` | 4 | `SettingsView.swift:357`, the tutorial step numbers |
| `theme::TOGGLE_RADIUS` | 5 | `WorkspaceView.swift:366`, the CMD and LIVE input mode toggle |
| `theme::BADGE_RADIUS` | 3 | `ContentView.swift:148` and `WorkspaceListView.swift:305`, unread badges |
| `theme::DISPLAY_TRACKING` | 0.4 pt | `CmuxTheme.swift:98`, letter spacing of display text |
| `theme::HAIRLINE_WIDTH` | 1 pt | `CmuxTheme.swift:119`, every `strokeBorder` |
| `theme::ATTACHMENT_DISABLED_OPACITY` | 0.55 | `AttachmentPicker.swift:29`, a disabled attachment button (the photo button uses it too until M6) |

**Rule: no raw colors in view code.** If a view needs a color that has no token, add a
semantic token to the theme module first, then use it.

## 3. Typography

| Role | Font | Sizes | Usage |
|---|---|---|---|
| Display | Departure Mono | 9, 10, 11, 12, 14, 16 | Keycaps, badges, short labels |
| Body | Geist Mono | 11, 13, 14 | Terminal-adjacent copy and inputs |

- Sizes are egui points and map one to one to the iOS app's points.
- Departure Mono is a pixel font. Its author recommends an 11 pt grid for crisp rendering.
- Display text uses 0.4 pt letter spacing.
- Geist Mono comes in Regular, Medium, and Bold. The files live in `assets/fonts/`.
- Controls may use compact 10 to 12 pt display labels. Editable and readable body text
  stays at 14 pt.

## 4. Spacing and layout

Spacing uses a 4 px base: 4, 8, 12, 16, 20, and 24.

Shapes follow the iOS theme: 1 px hairline borders in `DIVIDER`, 6 px corner radius on
keycaps (10 px horizontal and 6 px vertical padding), 12 px on hairline-bordered panels, and
14 px on cards.

The terminal is the scroll owner. It fills the width of the window and takes measured top and
bottom insets equal to the overlays above and below it.

### Layout by width

- **Narrow windows** use the phone-style stack: header, surface chip bar, terminal, then the
  accessory panel with a two-row shortcut grid and stacked input actions.
- **Wide windows** (at least 700 px) use the command deck, carried over from the iPad
  landscape layout: one input and action row, plus one horizontally distributed shortcut
  row. With no feedback message showing, the accessory panel stays at or below 15% of the
  window height.

## 5. Components

### Header

- **Structure**: workspace identity, battery badge for the connected Mac, workspace
  drawer. The surface chip bar sits directly below.
- **States**: idle, demo, busy during a surface change, error.
- **Accessibility**: labeled buttons and status cues that do not rely on color alone.

### Surface chip bar

- **Structure**: one chip per terminal surface in the active workspace, plus create and
  close controls.
- **States**: default, selected, busy.
- **Accessibility**: each chip has a text label and a selected state a screen reader can read.

### Terminal

- **Structure**: a canvas that draws the cell grid with Geist Mono on `TERMINAL_TEXT`.
  ANSI colors override per cell.
- **States**: live, reconnecting, selection active, history (a desktop addition).
- **Behavior**: full width, with the selection colors above.

### Accessory panel

- **Structure**: the CMD composer (command or live input), utility buttons, the submit
  action, a feedback line, and the shortcut grid of terminal keys.
- **Variants**: phone-style stack; wide command deck.
- **Spacing**: 4 px gaps between shortcut keys, 12 px outer padding in stacked layouts.
- **States**: idle, focused, live input, sending, success feedback, error.
- **Accessibility**: 44 px minimum for primary targets where space permits. Every key has an
  accessible label.

### Keycap

- **Structure**: a centered display label on a raised or sunken surface.
- **States**: default, active, disabled, loading.

### Bottom tab bar

- **Structure**: four tabs: WORKSPACES, ACTIVE, INBOX, SETTINGS. Labels are set in the
  display font.
- **States**: default, selected, badge (INBOX shows unread count).

## 6. Desktop additions

These have no iOS equivalent.

- **Keyboard passthrough.** When the LIVE field has focus, key presses go to the Mac
  terminal: text, Enter, Tab, Escape, Backspace, Delete, Home, End, Page Up and Down, the
  arrows, and Ctrl or Alt with those keys, a letter, or a digit (`views::passthrough`).
  Shift+Escape leaves the field, so keyboard-only users can reach the rest of the UI. A key
  the relay cannot name, such as F5, is not sent, and the status line says so.
- **Enter submits** in CMD mode; Shift+Enter starts a new line.
- **Ctrl+wheel and touchpad pinch zoom** change the terminal font size, 8 to 32 pt.
- **Terminal history.** Scrolling up past the top of the live terminal shows its history in
  the same viewport, under a HISTORY pill with a Back to live control (see the next
  section).
- **Drag and drop attachments** (planned, M6). Dropping files on the window starts an
  upload. Only files the user drops or picks are sent.

### Terminal history pill

The pill sits over the history view (`docs/specs/0008-terminal-history.md`). It reads
HISTORY, or HISTORY: OLDEST ROWS CUT when rows were cut from the oldest end, followed by a
BACK TO LIVE control. While a read is out on a relay known to serve history, a LOADING
HISTORY pill with no control shows over the live terminal instead. The pill is 30 pt tall,
centered 8 pt below the viewport's top, with a 15 pt corner radius and the display font at
11 pt.

| Role | Rust token | Value |
|---|---|---:|
| History pill fill | `theme::HISTORY_PILL_FILL` | Raised surface at 92% |
| History pill border | `theme::HISTORY_PILL_BORDER` | Accent yellow at 45% |
| History label | `theme::HISTORY_LABEL` | Accent yellow |
| Back to live | `theme::HISTORY_ACTION` | Accent blue |

## 7. Motion and interaction

No decorative motion. App-owned transitions take 100 to 300 ms with ease timing and exist to
show navigation or a state change. Do not animate layout dimensions continuously.

## 8. Depth and surface

Depth comes from tonal steps plus hairline borders. Nested surfaces step from `TERMINAL` to
`SURFACE` to `SURFACE_RAISED` or `SURFACE_SUNKEN`. `DIVIDER` provides 1 px containment.
Shadows are reserved for floating overlays.

## 9. Accessibility

Target contrast equivalent to WCAG 2.2 AA, a visible focus indicator on every control, full
keyboard operation, and screen reader labels through egui's AccessKit support (planned).
Do not use color as the only signal for state. The 34 px height of compact secondary
shortcut keys carries over from the iOS app as accepted debt: twelve shortcuts are on screen at
once and labels stay unambiguous.

| Item | Location | Why accepted | Exit |
|---|---|---|---|
| 34 px secondary shortcut keys | Accessory panel | Density keeps terminal space and all shortcuts visible | Revisit with user-configurable shortcut sets |
