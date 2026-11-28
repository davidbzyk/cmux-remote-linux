//! The terminal mirror, ported from `Terminal/TerminalView.swift` and
//! `Terminal/TerminalSelectionActionControls.swift`.
//!
//! The canvas paints the subscribed grid: run backgrounds (default backgrounds are skipped),
//! the selection frames, the text, underlines, the cursor, and the selection handles, under
//! CRT scanlines. It scrolls both ways, zooms with Ctrl+wheel or a touchpad pinch, and selects
//! text with a long press, as on iOS. The selection logic is `cmux_term`'s; this module feeds
//! it pointer positions in canvas coordinates. A plain click on the canvas is reported to the
//! caller, which starts typing into the terminal (a desktop addition,
//! `docs/specs/0007-click-to-type.md`).
//!
//! Desktop addition (`docs/specs/0008-terminal-history.md`): scrolling up past the top of the
//! live terminal reports [`HistoryGesture::Enter`], and [`show_history`] draws the fetched
//! history in its place until the user scrolls past its bottom, clicks it, or presses Back to
//! live. The wheel is never forwarded to the Mac.

use std::borrow::Cow;

use cmux_term::{
    Boundary, BoundaryDragSession, BoundaryDragUpdate, CellGrid, EpochChangeReason, FontMetrics,
    GesturePolicy, GridEpoch, GridGeometry, OverlayGeometry, Point, Selection, SelectionController,
    SelectionPhase, TEXT_PRESENTATION_SELECTOR, TerminalLayoutPolicy, cell_columns,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Event, Painter, Pos2, Rect, Role, Sense, Shadow, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, pos2, scroll_area::ScrollAreaOutput, style::ScrollAnimation,
    vec2,
};

use unicode_segmentation::UnicodeSegmentation;

use crate::active_state::TerminalSurface;
use crate::icons::{self, Icon};
use crate::theme::{self, Weight};
use crate::widgets;

/// `TerminalSelectionActionControls.controlSize`.
const SELECTION_CONTROL_SIZE: f32 = 44.0;

/// `TerminalSelectionActionControls.symbolSizeRange`.
const SELECTION_SYMBOL_RANGE: (f32, f32) = (15.0, 22.0);

/// The CRT scanline cycle: the shader darkens the first half of every 5 pt (`lineHeight`
/// 2.5, a sine band over `y * pi / 2.5`).
const SCANLINE_CYCLE: f32 = 5.0;

/// How long a zoom gesture may pause before it ends. Ctrl+wheel and egui's pinch events have
/// no end event, so a gesture ends after this long without one; the next event starts a new
/// gesture anchored at the size then.
pub const ZOOM_QUIET_SECS: f64 = 0.3;

/// How close to an edge, in points, a scroll offset counts as at that edge.
const SCROLL_EDGE: f32 = 0.5;

/// What the user asked of the history view this frame (a desktop addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryGesture {
    /// Scrolled up at the top of the live terminal.
    Enter,
    /// Scrolled down at the bottom of the history, clicked it, or pressed Back to live.
    Leave,
}

/// What one terminal frame reports to the ACTIVE view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalOutput {
    /// The canvas was clicked to type: a click with no selection shown that did not start a
    /// selection or a handle drag. A click that dismisses a selection does not count.
    pub clicked: bool,
    /// A history gesture, if any.
    pub history: Option<HistoryGesture>,
}

/// `TerminalSelectionActionControls.boundedSymbolSize`.
fn bounded_symbol_size(proposed: f32) -> f32 {
    proposed.clamp(SELECTION_SYMBOL_RANGE.0, SELECTION_SYMBOL_RANGE.1)
}

/// A long press waiting for its 0.4 s.
#[derive(Debug, Clone, Copy)]
struct Press {
    origin: Pos2,
    started: f64,
}

/// A zoom gesture in progress (`pinchAnchorFontSize` and the magnification so far).
#[derive(Debug, Clone, Copy)]
struct ZoomGesture {
    /// The font size when the gesture began.
    anchor: f64,
    /// The product of the gesture's zoom factors (`value.magnification`).
    magnification: f64,
    /// When the last zoom event arrived.
    last_event: f64,
}

/// A handle drag and where the pointer went down.
#[derive(Debug, Clone, Copy)]
struct HandleDrag {
    session: BoundaryDragSession,
    origin: Pos2,
}

/// The terminal's own view state (`TerminalView`'s `@State`): zoom, the selection controller,
/// and the values its `onChange` handlers compare against.
pub struct TerminalUi {
    font_size: f64,
    zoom: Option<ZoomGesture>,
    controller: SelectionController,
    observed_epoch: u64,
    observed_surface: Option<String>,
    observed_rev: i64,
    observed_scroll_request: u64,
    scroll_to_bottom: bool,
    press: Option<Press>,
    /// A long press was recognized; pointer moves extend the selection until release.
    selecting: bool,
    drag: Option<HandleDrag>,
    /// The press that is down started a selection or a handle drag, so its release is no tap.
    swallow_click: bool,
    /// The live terminal was scrolled to its top last frame (a desktop addition).
    live_at_top: bool,
    /// The history was scrolled to its bottom last frame (a desktop addition).
    history_at_bottom: bool,
    /// The history was shown last frame (a desktop addition).
    showed_history: bool,
}

impl TerminalUi {
    /// Fresh state for a terminal that shows `surface`. `large_screen` picks the 11 pt (iPad)
    /// default font size over 8 pt (iPhone).
    pub fn new(surface: &TerminalSurface, large_screen: bool, scroll_request: u64) -> Self {
        Self {
            font_size: TerminalLayoutPolicy::default_font_size(large_screen),
            zoom: None,
            controller: SelectionController::new(GridEpoch::INITIAL, surface.rev),
            observed_epoch: surface.grid.selection_epoch_id(),
            observed_surface: surface.subscribed.clone(),
            observed_rev: surface.rev,
            observed_scroll_request: scroll_request,
            scroll_to_bottom: false,
            press: None,
            selecting: false,
            drag: None,
            swallow_click: false,
            live_at_top: false,
            history_at_bottom: false,
            showed_history: false,
        }
    }

    /// The font size in points.
    pub fn font_size(&self) -> f64 {
        self.font_size
    }

    /// The selection controller.
    pub fn controller(&self) -> &SelectionController {
        &self.controller
    }

    /// The `onChange` handlers of `TerminalView.swift:174-183`, in their order: a new grid
    /// epoch, a new subscribed surface, and a new revision.
    fn bridge_epochs(&mut self, surface: &TerminalSurface) {
        let epoch = surface.grid.selection_epoch_id();
        if epoch != self.observed_epoch {
            self.observed_epoch = epoch;
            self.controller
                .advance_grid_epoch(surface.grid.selection_epoch_change_reason());
        }
        if surface.subscribed != self.observed_surface {
            self.observed_surface.clone_from(&surface.subscribed);
            self.controller
                .advance_grid_epoch(EpochChangeReason::SurfaceChanged);
        }
        if surface.rev != self.observed_rev {
            self.observed_rev = surface.rev;
            self.controller.ordinary_revision_changed(surface.rev);
        }
    }

    /// Applies this frame's zoom `factor` at time `now` (seconds), as `MagnifyGesture`'s
    /// `onChanged` does: the first event of a gesture dismisses the selection
    /// (`pinchBegan`) and notes the font size, and each event sets the size to that anchor
    /// times the gesture's total magnification, clamped to 8-32 pt. A factor of 1 (no zoom
    /// event this frame) changes nothing; a gesture ends after [`ZOOM_QUIET_SECS`] without
    /// one.
    ///
    /// Safety guard: a factor that is not finite and positive is ignored, as is an event that
    /// would make the magnification so.
    pub fn zoom(&mut self, factor: f32, now: f64) {
        if self
            .zoom
            .is_some_and(|gesture| now - gesture.last_event >= ZOOM_QUIET_SECS)
        {
            self.zoom = None;
        }
        let factor = f64::from(factor);
        if (factor - 1.0).abs() <= f64::from(f32::EPSILON) || !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let gesture = match self.zoom {
            Some(gesture) => gesture,
            None => {
                self.controller.pinch_began();
                ZoomGesture {
                    anchor: self.font_size,
                    magnification: 1.0,
                    last_event: now,
                }
            }
        };
        let magnification = gesture.magnification * factor;
        if !magnification.is_finite() || magnification <= 0.0 {
            return;
        }
        self.zoom = Some(ZoomGesture {
            magnification,
            last_event: now,
            ..gesture
        });
        self.font_size = TerminalLayoutPolicy::clamp_font_size(gesture.anchor * magnification);
    }
}

/// The insets the ACTIVE view gives the terminal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Insets {
    /// `topContentInset`.
    pub top: f32,
    /// `bottomContentInset`.
    pub bottom: f32,
    /// The window's bottom safe area, which the selection controls also clear.
    pub safe_bottom: f32,
}

/// The terminal viewport inside `area`: between the insets, never inverted.
fn viewport_rect(area: Rect, insets: Insets) -> Rect {
    let top = insets.top.max(0.0);
    let bottom = insets.bottom.max(0.0);
    Rect::from_min_max(
        pos2(area.left(), area.top() + top),
        pos2(area.right(), (area.bottom() - bottom).max(area.top() + top)),
    )
}

/// The size of a grid's scrolled content (`TerminalLayoutPolicy`), in points.
struct ContentLayout {
    /// How many columns are drawn.
    columns: usize,
    width: f32,
    height: f32,
    /// The empty space below the last row (`bottomScrollPadding`).
    padding: f32,
}

impl ContentLayout {
    fn new(viewport: Rect, grid: &CellGrid, metrics: &FontMetrics) -> Self {
        let viewport_columns =
            TerminalLayoutPolicy::viewport_columns(f64::from(viewport.width()), metrics.cell_width);
        let columns = TerminalLayoutPolicy::content_columns(
            viewport_columns,
            grid.cols(),
            grid.cursor.x,
            grid.max_rendered_columns(),
        );
        let width = TerminalLayoutPolicy::content_width(
            f64::from(viewport.width()),
            columns,
            metrics.cell_width,
        );
        let height = TerminalLayoutPolicy::content_height(
            f64::from(viewport.height()),
            grid.row_count(),
            metrics.line_height,
        );
        let padding = TerminalLayoutPolicy::bottom_scroll_padding(metrics.line_height);
        // Point sizes; narrowing for layout is intended.
        #[allow(clippy::cast_possible_truncation)]
        let (width, height, padding) = (width as f32, height as f32, padding as f32);
        Self {
            columns,
            width,
            height,
            padding,
        }
    }
}

/// This frame's vertical wheel motion in egui's sign: positive scrolls up, toward older rows.
/// Only a plain wheel counts: not a zoom wheel (Ctrl or Cmd), a horizontal one (Shift), or
/// one with Alt.
fn vertical_wheel(ui: &Ui) -> f32 {
    ui.input(|i| {
        i.events
            .iter()
            .map(|event| match event {
                Event::MouseWheel {
                    delta, modifiers, ..
                } if !(modifiers.ctrl
                    || modifiers.command
                    || modifiers.mac_cmd
                    || modifiers.shift
                    || modifiers.alt) =>
                {
                    delta.y
                }
                _ => 0.0,
            })
            .sum()
    })
}

/// Whether a scroll area ended its frame at its top.
fn scrolled_to_top<R>(output: &ScrollAreaOutput<R>) -> bool {
    output.state.clamped_offset().y <= SCROLL_EDGE
}

/// Whether a scroll area ended its frame at its bottom.
fn scrolled_to_bottom<R>(output: &ScrollAreaOutput<R>) -> bool {
    let offset = output.state.clamped_offset().y;
    let max = (output.content_size.y - output.inner_rect.height()).max(0.0);
    offset >= max - SCROLL_EDGE
}

/// Cell metrics for `font_size`, measured from the bundled Geist Mono faces like
/// `TerminalFontMetrics`.
fn measure(ui: &Ui, font_size: f64) -> FontMetrics {
    // Font sizes are 8 to 32 pt, so narrowing is exact enough for drawing.
    #[allow(clippy::cast_possible_truncation)]
    let size = font_size as f32;
    ui.fonts_mut(|f| {
        let regular = theme::mono_font(size, Weight::Regular);
        let bold = theme::mono_font(size, Weight::Bold);
        FontMetrics::from_measurements(
            font_size,
            f64::from(f.glyph_width(&regular, '0')),
            f64::from(f.glyph_width(&bold, '0')),
            f64::from(f.row_height(&regular)),
            f64::from(f.row_height(&bold)),
        )
    })
}

/// Draws the terminal into `area`, the whole ACTIVE screen, with its viewport between the
/// insets. When `interactive` is false (a screen fading out) it only paints.
///
/// Returns whether the canvas was clicked to type, and [`HistoryGesture::Enter`] when the
/// wheel scrolled up with the terminal already at its top.
pub fn show(
    ui: &mut Ui,
    area: Rect,
    surface: &TerminalSurface,
    insets: Insets,
    scroll_request: u64,
    state: &mut TerminalUi,
    interactive: bool,
) -> TerminalOutput {
    state.bridge_epochs(surface);
    if scroll_request != state.observed_scroll_request {
        state.observed_scroll_request = scroll_request;
        state.scroll_to_bottom = true;
    }

    let viewport = viewport_rect(area, insets);
    let pointer_inside = interactive && ui.rect_contains_pointer(viewport);
    if pointer_inside {
        let (factor, now) = ui.input(|i| (i.zoom_delta(), i.time));
        state.zoom(factor, now);
    }
    let metrics = measure(ui, state.font_size);

    // `CmuxTheme.terminalViewportBackground` behind everything.
    ui.painter()
        .rect_filled(area, 0.0, theme::TERMINAL_VIEWPORT_BG);

    let grid = &surface.grid;
    let layout = ContentLayout::new(viewport, grid, &metrics);

    let mut viewport_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(viewport)
            .id_salt("terminal-viewport"),
    );
    viewport_ui.set_clip_rect(viewport.intersect(ui.clip_rect()));
    let allows_scrolling = state.controller.allows_scrolling() && state.drag.is_none();
    // A desktop addition: a wheel up with the terminal already at its top asks for history.
    let history =
        (pointer_inside && allows_scrolling && state.live_at_top && vertical_wheel(ui) > 0.0)
            .then_some(HistoryGesture::Enter);
    state.history_at_bottom = false;
    let mut scroll_area = egui::ScrollArea::both();
    // Back from history, the live terminal jumps to its bottom rather than animating: the view
    // changed anyway, and a wheel still settling would cancel an animated scroll at once.
    let back_from_history = std::mem::take(&mut state.showed_history);
    if back_from_history && std::mem::take(&mut state.scroll_to_bottom) {
        scroll_area = scroll_area
            .vertical_scroll_offset((layout.height + layout.padding - viewport.height()).max(0.0));
    }
    let mut clicked = false;
    let output = scroll_area
        .id_salt("terminal-scroll")
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .scroll_source(if allows_scrolling {
            egui::scroll_area::ScrollSource::default()
        } else {
            egui::scroll_area::ScrollSource::NONE
        })
        .show(&mut viewport_ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (canvas, response) =
                ui.allocate_exact_size(vec2(layout.width, layout.height), Sense::click());
            if std::mem::take(&mut state.scroll_to_bottom) {
                // Only the vertical scroll view scrolls (`verticalScroll.scrollTo`), to the
                // bottom anchor below the padding; the columns in view stay. The scroll
                // area takes the delta after this frame's content, so it bounds the target
                // by the content as it is now.
                let bottom = (layout.height + layout.padding - viewport.height()).max(0.0);
                let offset = viewport.top() - canvas.top();
                ui.scroll_with_delta_animation(
                    vec2(0.0, offset - bottom),
                    ScrollAnimation::duration(SCROLL_TO_BOTTOM_SECS),
                );
            }
            ui.allocate_exact_size(vec2(layout.width, layout.padding), Sense::hover());
            let clip = ui.clip_rect();
            paint_canvas(
                ui.painter(),
                canvas,
                clip,
                grid,
                &metrics,
                layout.columns,
                state.controller.selection(),
                state.controller.phase() == SelectionPhase::Selected,
            );
            paint_scanlines(ui.painter(), canvas, clip);
            widgets::accessibility_identifier(&response, "TerminalCanvasBackground");
            widgets::describe(&response, Role::Image, "Terminal viewport background", true);
            widgets::accessibility_value(&response, || "opaque-black".to_owned());
            if interactive {
                clicked = handle_pointer(ui, &response, canvas, clip, surface, &metrics, state);
            }
        });
    state.live_at_top = scrolled_to_top(&output);

    let viewport_response = ui.interact(
        viewport,
        ui.scope_id().with("terminal-viewport-a11y"),
        Sense::hover(),
    );
    widgets::accessibility_identifier(&viewport_response, "TerminalViewport");
    widgets::describe(
        &viewport_response,
        Role::ScrollView,
        "Terminal output",
        true,
    );
    widgets::accessibility_value(&viewport_response, || {
        accessibility_value(grid, &state.controller)
    });

    if state.controller.shows_action_controls() {
        let bottom = insets.bottom.max(0.0) + insets.safe_bottom.max(0.0);
        selection_controls(ui, area, bottom, state);
    }
    TerminalOutput { clicked, history }
}

/// Draws `grid`, the shown surface's history, in place of the live terminal: no cursor and no
/// selection, opening at its bottom, under the HISTORY pill, which also says when the oldest
/// rows were cut (`truncated`). A desktop addition (`docs/specs/0008-terminal-history.md`).
///
/// Returns [`HistoryGesture::Leave`] when the wheel scrolled down with the history already at
/// its bottom, when Back to live was pressed, or when the canvas was clicked; a click also
/// counts as a click to type.
pub fn show_history(
    ui: &mut Ui,
    area: Rect,
    grid: &CellGrid,
    truncated: bool,
    insets: Insets,
    state: &mut TerminalUi,
    interactive: bool,
) -> TerminalOutput {
    let viewport = viewport_rect(area, insets);
    let pointer_inside = interactive && ui.rect_contains_pointer(viewport);
    if pointer_inside {
        let (factor, now) = ui.input(|i| (i.zoom_delta(), i.time));
        state.zoom(factor, now);
    }
    let metrics = measure(ui, state.font_size);
    ui.painter()
        .rect_filled(area, 0.0, theme::TERMINAL_VIEWPORT_BG);
    let layout = ContentLayout::new(viewport, grid, &metrics);

    let mut history = (pointer_inside && state.history_at_bottom && vertical_wheel(ui) < 0.0)
        .then_some(HistoryGesture::Leave);
    state.live_at_top = false;
    state.showed_history = true;
    let mut viewport_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(viewport)
            .id_salt("terminal-history-viewport"),
    );
    viewport_ui.set_clip_rect(viewport.intersect(ui.clip_rect()));
    let mut clicked = false;
    // Each history read is a new grid with a new epoch, so its scroll area starts fresh,
    // stuck to its bottom.
    let output = egui::ScrollArea::both()
        .id_salt(("terminal-history-scroll", grid.selection_epoch_id()))
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .stick_to_bottom(true)
        .show(&mut viewport_ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (canvas, response) =
                ui.allocate_exact_size(vec2(layout.width, layout.height), Sense::click());
            ui.allocate_exact_size(vec2(layout.width, layout.padding), Sense::hover());
            let clip = ui.clip_rect();
            paint_canvas(
                ui.painter(),
                canvas,
                clip,
                grid,
                &metrics,
                layout.columns,
                None,
                false,
            );
            paint_scanlines(ui.painter(), canvas, clip);
            clicked = interactive && response.clicked();
        });
    state.history_at_bottom = scrolled_to_bottom(&output);

    let viewport_response = ui.interact(
        viewport,
        ui.scope_id().with("terminal-history-a11y"),
        Sense::hover(),
    );
    widgets::accessibility_identifier(&viewport_response, "TerminalHistoryViewport");
    widgets::describe(
        &viewport_response,
        Role::ScrollView,
        "Terminal history",
        true,
    );
    widgets::accessibility_value(&viewport_response, || rows_summary(grid));

    let label = if truncated {
        "HISTORY: OLDEST ROWS CUT"
    } else {
        "HISTORY"
    };
    if history_pill(ui, viewport, label, true, interactive) || clicked {
        history = Some(HistoryGesture::Leave);
    }
    TerminalOutput { clicked, history }
}

/// Shows that a history read is out, over the live terminal (a desktop addition).
pub fn show_history_loading(ui: &mut Ui, area: Rect, insets: Insets) {
    history_pill(
        ui,
        viewport_rect(area, insets),
        "LOADING HISTORY",
        false,
        false,
    );
}

/// The pill at the top of the viewport: `label` and, when `back` is set, the Back to live
/// control. Returns whether that control was clicked.
fn history_pill(ui: &mut Ui, viewport: Rect, label: &str, back: bool, interactive: bool) -> bool {
    const HEIGHT: f32 = 30.0;
    const PADDING: f32 = 12.0;
    const GAP: f32 = 14.0;
    const TOP: f32 = 8.0;
    let font = theme::display_font(11.0);
    let painter = ui.painter_at(viewport);
    let label_galley = painter.layout_no_wrap(label.to_owned(), font.clone(), theme::HISTORY_LABEL);
    let back_galley = back
        .then(|| painter.layout_no_wrap("BACK TO LIVE".to_owned(), font, theme::HISTORY_ACTION));
    let width = 2.0 * PADDING
        + label_galley.size().x
        + back_galley
            .as_ref()
            .map_or(0.0, |galley| GAP + galley.size().x);
    let pill = Rect::from_min_size(
        pos2(viewport.center().x - width / 2.0, viewport.top() + TOP),
        vec2(width, HEIGHT),
    );
    widgets::paint_bordered(
        &painter,
        pill,
        theme::radius(15),
        theme::HISTORY_PILL_FILL,
        theme::HISTORY_PILL_BORDER,
    );
    let label_rect = Rect::from_min_size(
        pos2(
            pill.left() + PADDING,
            pill.center().y - label_galley.size().y / 2.0,
        ),
        label_galley.size(),
    );
    let label_response = ui.interact(
        label_rect,
        ui.scope_id().with("terminal-history-label"),
        Sense::hover(),
    );
    widgets::accessibility_identifier(&label_response, "TerminalHistoryIndicator");
    widgets::describe(&label_response, Role::Label, label, true);
    painter.galley(label_rect.min, label_galley, theme::HISTORY_LABEL);

    let Some(back_galley) = back_galley else {
        return false;
    };
    let back_rect = Rect::from_min_max(pos2(label_rect.right() + GAP / 2.0, pill.top()), pill.max);
    let sense = if interactive {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(
        back_rect,
        ui.scope_id().with("terminal-history-back"),
        sense,
    );
    widgets::accessibility_identifier(&response, "TerminalHistoryBackButton");
    widgets::describe(&response, Role::Button, "Back to live", interactive);
    let opacity = if response.is_pointer_button_down_on() {
        0.75
    } else {
        1.0
    };
    let text_pos = pos2(
        back_rect.left() + GAP / 2.0,
        pill.center().y - back_galley.size().y / 2.0,
    );
    painter.galley(
        text_pos,
        back_galley,
        theme::HISTORY_ACTION.gamma_multiply(opacity),
    );
    let clicked = interactive && response.clicked();
    if interactive {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

/// The viewport's accessibility value: the selection summary, or the first six rows with text.
pub fn accessibility_value(grid: &CellGrid, controller: &SelectionController) -> String {
    if controller.selection().is_some() {
        return format!(
            "{} characters selected across {} lines",
            controller.selected_character_count(),
            controller.selected_line_count()
        );
    }
    rows_summary(grid)
}

/// The first six rows with text, trimmed, one per line.
fn rows_summary(grid: &CellGrid) -> String {
    grid.render_rows()
        .iter()
        .take(6)
        .map(|row| row.plain_text.trim_matches(is_horizontal_whitespace))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Foundation's `CharacterSet.whitespaces`: tab and the space separators, without line breaks.
fn is_horizontal_whitespace(c: char) -> bool {
    c == '\t'
        || (c.is_whitespace()
            && !matches!(
                c,
                '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
            ))
}

/// A canvas rectangle as a screen rectangle under `origin`.
fn screen_rect(origin: Pos2, rect: cmux_term::Rect) -> Rect {
    // Canvas coordinates are points; narrowing for drawing is intended.
    #[allow(clippy::cast_possible_truncation)]
    Rect::from_min_size(
        pos2(origin.x + rect.x as f32, origin.y + rect.y as f32),
        vec2(rect.width as f32, rect.height as f32),
    )
}

/// A screen position as a canvas point.
fn canvas_point(canvas: Rect, pos: Pos2) -> Point {
    Point::new(
        f64::from(pos.x - canvas.left()),
        f64::from(pos.y - canvas.top()),
    )
}

/// Paints the grid, the selection, the cursor, and the handles. Rows outside `clip` are
/// skipped; what is drawn matches drawing every row.
#[allow(clippy::too_many_arguments)]
fn paint_canvas(
    painter: &Painter,
    canvas: Rect,
    clip: Rect,
    grid: &CellGrid,
    metrics: &FontMetrics,
    visible_columns: usize,
    selection: Option<&Selection>,
    shows_handles: bool,
) {
    let painter = painter.with_clip_rect(clip.intersect(canvas));
    let layout = metrics.layout();
    let origin = canvas.min;
    let offset = GridGeometry::CANVAS_ORIGIN;
    let line_height = metrics.line_height;
    let rows = grid.render_rows();
    let visible_rows = {
        let to_row = |y: f32| (f64::from(y - origin.y) - offset.y) / line_height;
        // Row indexes are small and non-negative after the clamp.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let first = to_row(clip.top()).floor().max(0.0) as usize;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let last = (to_row(clip.bottom()).ceil().max(0.0) as usize).min(rows.len());
        first.min(last)..last
    };
    // Font sizes are 8 to 32 pt; narrowing is intended.
    #[allow(clippy::cast_possible_truncation)]
    let font_size = metrics.font_size as f32;
    let regular = theme::mono_font(font_size, Weight::Regular);
    let bold = theme::mono_font(font_size, Weight::Bold);

    let run_rect = |run: &cmux_term::RenderRun, row: usize| {
        screen_rect(
            origin,
            layout.run_frame(run, row).offset_by(offset.x, offset.y),
        )
    };

    for y in visible_rows.clone() {
        let Some(row) = rows.get(y) else { continue };
        for run in row.runs.iter().filter(|r| r.start_column < visible_columns) {
            if run.attr.bg.is_default() || run.columns == 0 {
                continue;
            }
            painter.rect_filled(
                run_rect(run, y),
                0.0,
                theme::terminal_color(run.attr.bg.resolve()),
            );
        }
    }

    if let Some(selection) = selection {
        for frame in OverlayGeometry::frames(selection, layout) {
            let rect = screen_rect(origin, frame);
            painter.rect_filled(rect, 0.0, theme::TERMINAL_SELECTION_FILL);
            painter.rect_stroke(
                rect.shrink(0.5),
                0.0,
                Stroke::new(1.0, theme::TERMINAL_SELECTION_OUTLINE),
                StrokeKind::Middle,
            );
        }
    }

    for y in visible_rows {
        let Some(row) = rows.get(y) else { continue };
        for run in row.runs.iter().filter(|r| r.start_column < visible_columns) {
            let rect = run_rect(run, y);
            let color = theme::terminal_color(run.attr.fg.resolve());
            let font = if run.attr.bold { &bold } else { &regular };
            // egui draws a variation selector as a missing glyph; the text presentation it
            // asks for is what egui draws anyway.
            let text: Cow<'_, str> = if run.text.contains(TEXT_PRESENTATION_SELECTOR) {
                Cow::Owned(run.text.replace(TEXT_PRESENTATION_SELECTOR, ""))
            } else {
                Cow::Borrowed(run.text.as_str())
            };
            let run_painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
            let galley = run_painter.layout_no_wrap(text.to_string(), font.clone(), color);
            // Run widths are small column counts; the product is exact enough for drawing.
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let expected = (run.columns as f64 * metrics.cell_width) as f32;
            let graphemes = if (galley.size().x - expected).abs() > RUN_WIDTH_TOLERANCE {
                grapheme_columns(&text, run.columns)
            } else {
                None
            };
            match graphemes {
                Some(graphemes) => {
                    for (column, grapheme) in graphemes {
                        // Columns are below the run's column count.
                        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
                        let x = (column as f64 * metrics.cell_width) as f32;
                        run_painter.text(
                            rect.min + vec2(x, 0.0),
                            Align2::LEFT_TOP,
                            grapheme,
                            font.clone(),
                            color,
                        );
                    }
                }
                None => run_painter.galley(rect.min, galley, color),
            }
            if run.attr.underline && run.columns > 0 {
                let thickness = (font_size / 12.0).max(1.0);
                painter.rect_filled(
                    Rect::from_min_size(
                        pos2(rect.left(), rect.bottom() - 2.0),
                        vec2(rect.width(), thickness),
                    ),
                    0.0,
                    color,
                );
            }
        }
    }

    let columns = i64::try_from(visible_columns).unwrap_or(i64::MAX);
    let row_count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    if TerminalLayoutPolicy::is_cursor_renderable(grid.cursor, columns, row_count) {
        // The cursor is inside the grid, so the products are small.
        #[allow(clippy::cast_precision_loss)]
        let cursor = cmux_term::Rect::new(
            offset.x + grid.cursor.x as f64 * metrics.cell_width,
            offset.y + grid.cursor.y as f64 * metrics.line_height,
            metrics.cell_width,
            metrics.line_height,
        );
        painter.rect_filled(screen_rect(origin, cursor), 0.0, theme::TERMINAL_CURSOR);
    }

    if let (true, Some(selection)) = (shows_handles, selection) {
        // Handle sizes are small constants.
        #[allow(clippy::cast_possible_truncation)]
        let (radius, outline) = (
            GesturePolicy::VISIBLE_HANDLE_DIAMETER as f32 / 2.0,
            GesturePolicy::VISIBLE_HANDLE_OUTLINE_WIDTH as f32,
        );
        for boundary in [Boundary::Start, Boundary::End] {
            let Some(center) = OverlayGeometry::handle_center(boundary, selection, layout) else {
                continue;
            };
            #[allow(clippy::cast_possible_truncation)]
            let center = pos2(origin.x + center.x as f32, origin.y + center.y as f32);
            painter.circle(
                center,
                radius,
                theme::TERMINAL_SELECTION_FILL,
                Stroke::new(outline, theme::TERMINAL_SELECTION_OUTLINE),
            );
        }
    }
}

/// How long the scroll to the bottom takes. Swift springs there with a 0.25 s response and
/// 0.9 damping (`TerminalView.swift:145-147`); egui eases in and out over a fixed time.
const SCROLL_TO_BOTTOM_SECS: f32 = 0.25;

/// How far a run's laid-out width may differ from its columns before each grapheme is placed
/// at its own column. Text the bundled fonts hold lays out within 0.02 pt of its columns at
/// every size; a glyph from a fallback font is a third of a column off or more.
const RUN_WIDTH_TOLERANCE: f32 = 0.1;

/// Each grapheme of a run and the column it starts at, or `None` when there is nothing to place
/// (a run of one column or none) or the text does not add up to the run's columns (a wide
/// glyph's run), which keeps the run as one galley.
///
/// A grapheme takes the columns of its scalars, by the widths `RenderRow::new` laid the run
/// out with: none for a zero-width scalar (`cmux_term::cell_columns` returns 0), and one for
/// each other scalar, since a run of several columns merges only one-column cells. So the flag
/// `🇺🇸`, two regional indicators, takes two columns. Counting widths per scalar inside the run
/// also holds when a producer width span narrowed a wide scalar to one column.
///
/// A **Linux improvement** over `TerminalView.swift:288-304`, which draws each run as one
/// text: a glyph the bundled fonts lack falls back to a font with another advance, and in
/// one galley it would push the rest of the run off its columns and under the run's clip.
fn grapheme_columns(text: &str, columns: usize) -> Option<Vec<(usize, &str)>> {
    if columns < 2 {
        return None;
    }
    let mut column = 0;
    let placed: Vec<(usize, &str)> = text
        .graphemes(true)
        .map(|grapheme| {
            let start = column;
            column += grapheme.chars().filter(|c| cell_columns(*c) > 0).count();
            (start, grapheme)
        })
        .collect();
    (column == columns).then_some(placed)
}

/// The scanline darkening over the visible part of the canvas: one band in the first half of
/// every 5 pt cycle.
fn paint_scanlines(painter: &Painter, canvas: Rect, clip: Rect) {
    let visible = canvas.intersect(clip);
    if !visible.is_positive() {
        return;
    }
    let first = ((visible.top() - canvas.top()) / SCANLINE_CYCLE).floor();
    let mut y = canvas.top() + first * SCANLINE_CYCLE;
    while y < visible.bottom() {
        let band = Rect::from_min_max(
            pos2(visible.left(), y.max(visible.top())),
            pos2(
                visible.right(),
                (y + SCANLINE_CYCLE / 2.0).min(visible.bottom()),
            ),
        );
        if band.is_positive() {
            painter.rect_filled(band, 0.0, theme::TERMINAL_SCANLINE);
        }
        y += SCANLINE_CYCLE;
    }
}

/// The handle centers of the current selection, in canvas coordinates.
fn handle_centers(state: &TerminalUi, metrics: &FontMetrics) -> Option<(Point, Point)> {
    if state.controller.phase() != SelectionPhase::Selected {
        return None;
    }
    let selection = state.controller.selection()?;
    let layout = metrics.layout();
    Some((
        OverlayGeometry::handle_center(Boundary::Start, selection, layout)?,
        OverlayGeometry::handle_center(Boundary::End, selection, layout)?,
    ))
}

/// `selectedBoundary(at:in:)`: the handle under `point`, inside the visible part of the canvas.
fn boundary_at(
    state: &TerminalUi,
    metrics: &FontMetrics,
    point: Point,
    visible: cmux_term::Rect,
) -> Option<Boundary> {
    if visible.width < GesturePolicy::HANDLE_HIT_DIAMETER
        || visible.height < GesturePolicy::HANDLE_HIT_DIAMETER
    {
        return None;
    }
    let (start, end) = handle_centers(state, metrics)?;
    GesturePolicy::boundary(point, start, end, visible)
}

fn visual_center(state: &TerminalUi, metrics: &FontMetrics, boundary: Boundary) -> Option<Point> {
    let (start, end) = handle_centers(state, metrics)?;
    Some(match boundary {
        Boundary::Start => start,
        Boundary::End => end,
    })
}

/// The long press, handle drag, and cancel tap recognizers. Returns whether the canvas was
/// clicked to type (see [`show`]).
fn handle_pointer(
    ui: &Ui,
    response: &egui::Response,
    canvas: Rect,
    clip: Rect,
    surface: &TerminalSurface,
    metrics: &FontMetrics,
    state: &mut TerminalUi,
) -> bool {
    let geometry = metrics.geometry();
    let visible = {
        let v = clip.intersect(canvas);
        cmux_term::Rect::new(
            f64::from(v.left() - canvas.left()),
            f64::from(v.top() - canvas.top()),
            f64::from(v.width().max(0.0)),
            f64::from(v.height().max(0.0)),
        )
    };
    let (pos, pressed, down, released, now) = ui.input(|i| {
        (
            i.pointer.interact_pos(),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.time,
        )
    });
    let Some(pos) = pos else { return false };
    let point = canvas_point(canvas, pos);

    if pressed && response.hovered() {
        state.swallow_click = false;
        if let Some(boundary) = boundary_at(state, metrics, point, visible) {
            if let Some(center) = visual_center(state, metrics, boundary) {
                state.drag = Some(HandleDrag {
                    session: BoundaryDragSession::new(
                        state.controller.epoch(),
                        boundary,
                        center,
                        point,
                    ),
                    origin: pos,
                });
                state.swallow_click = true;
            }
        } else if geometry
            .strict_position(point, &surface.grid.selection_snapshot())
            .is_some()
        {
            state.press = Some(Press {
                origin: pos,
                started: now,
            });
        }
    }

    if let Some(mut drag) = state.drag {
        let translation = Point::new(
            f64::from(pos.x - drag.origin.x),
            f64::from(pos.y - drag.origin.y),
        );
        let update = if down {
            BoundaryDragUpdate::Changed
        } else {
            BoundaryDragUpdate::Ended
        };
        if let Some(center) = drag.session.adjustment_center(update, translation)
            && let Some(adjusted) = state.controller.adjust_selection_boundary(
                drag.session.active_boundary(),
                center,
                geometry,
                drag.session.epoch(),
            )
            && adjusted != drag.session.active_boundary()
            && let Some(adjusted_center) = visual_center(state, metrics, adjusted)
        {
            drag.session
                .retarget(adjusted, adjusted_center, translation);
        }
        state.drag = down.then_some(drag);
    }

    if let Some(press) = state.press {
        if !down || f64::from(pos.distance(press.origin)) > GesturePolicy::MAXIMUM_PRESS_DISTANCE {
            state.press = None;
        } else if now - press.started >= GesturePolicy::MINIMUM_PRESS_DURATION_SECS {
            state.press = None;
            let snapshot = surface.grid.selection_snapshot();
            state.controller.recognize_press(point, &snapshot, geometry);
            state.controller.move_selection(point, geometry);
            state.selecting = true;
            state.swallow_click = true;
        } else {
            let remaining = GesturePolicy::MINIMUM_PRESS_DURATION_SECS - (now - press.started);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(remaining.max(0.0)));
        }
    }

    if state.selecting {
        state.controller.move_selection(point, geometry);
        if !down || released {
            if state.controller.phase() == SelectionPhase::Selecting {
                state.controller.end_selection();
            }
            state.selecting = false;
        }
    }

    // The cancel tap, and `TerminalCanvas.onTapGesture` (`TerminalView.swift:97-101`): a tap
    // off the handles dismisses a finished selection and does nothing else. With no selection
    // shown, iOS does nothing; here the click is the desktop click to type.
    if response.clicked() && !std::mem::take(&mut state.swallow_click) {
        match state.controller.phase() {
            SelectionPhase::Selected => {
                if boundary_at(state, metrics, point, visible).is_none() {
                    state.controller.cancel_selection();
                }
            }
            SelectionPhase::Idle => return true,
            SelectionPhase::Selecting => {}
        }
    } else if released {
        state.swallow_click = false;
    }
    false
}

/// `TerminalSelectionActionControls`, 12 pt above the bottom inset and the safe area
/// (`.padding(.bottom, bottomInset + bottomSafeAreaInset + 12)`).
fn selection_controls(ui: &mut Ui, area: Rect, bottom_inset: f32, state: &mut TerminalUi) {
    let side = SELECTION_CONTROL_SIZE;
    let size = vec2(8.0 + side + 8.0 + side + 8.0, side + 16.0);
    let rect = Rect::from_min_size(
        pos2(
            area.center().x - size.x / 2.0,
            area.bottom() - bottom_inset - 12.0 - size.y,
        ),
        size,
    );
    let painter = ui.painter();
    let corner = theme::radius(theme::SECTION_RADIUS);
    painter.add(
        Shadow {
            offset: [0, 6],
            blur: 24,
            spread: 0,
            color: theme::HARD_SHADOW,
        }
        .as_shape(rect, corner),
    );
    widgets::paint_bordered(painter, rect, corner, theme::SURFACE, theme::DIVIDER);
    let container = ui.interact(
        rect,
        ui.scope_id().with("selection-controls"),
        Sense::click(),
    );
    widgets::accessibility_identifier(&container, "TerminalSelectionActionControls");

    let symbol = bounded_symbol_size(SELECTION_SYMBOL_RANGE.0);
    let copy_rect = Rect::from_min_size(rect.min + vec2(8.0, 8.0), Vec2::splat(side));
    let cancel_rect = copy_rect.translate(vec2(side + 8.0, 0.0));

    let copy = control(
        ui,
        copy_rect,
        "selection-copy",
        Icon::DocOnDoc,
        symbol,
        theme::TERMINAL_SELECTION_CONTROL,
        theme::CANVAS,
        None,
    );
    widgets::accessibility_identifier(&copy, "TerminalCopySelectionButton");
    widgets::describe(&copy, Role::Button, "Copy terminal selection", true);
    let cancel = control(
        ui,
        cancel_rect,
        "selection-cancel",
        Icon::Xmark,
        symbol,
        theme::SURFACE_RAISED,
        theme::INK,
        Some(theme::DIVIDER),
    );
    widgets::accessibility_identifier(&cancel, "TerminalCancelSelectionButton");
    widgets::describe(&cancel, Role::Button, "Cancel terminal selection", true);

    if copy.clicked()
        && let Some(outcome) = state.controller.copy_selection()
    {
        ui.ctx().copy_text(outcome.into_text());
    }
    if cancel.clicked() {
        state.controller.cancel_selection();
    }
}

#[allow(clippy::too_many_arguments)]
fn control(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    icon: Icon,
    symbol: f32,
    fill: Color32,
    fg: Color32,
    border: Option<Color32>,
) -> egui::Response {
    let response = ui
        .interact(rect, ui.scope_id().with(id), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let corner = CornerRadius::same(theme::KEYCAP_RADIUS);
    let painter = ui.painter();
    painter.rect_filled(rect, corner, fill);
    if let Some(border) = border {
        painter.rect_stroke(rect, corner, theme::hairline(border), StrokeKind::Inside);
    }
    icons::paint(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(symbol)),
        icon,
        fg,
        fill,
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmux_client::stores::{EpochReason, InputStatus, SurfaceState, TerminalScreen};
    use cmux_proto::CursorPos;

    #[test]
    fn the_symbol_size_is_clamped_like_swift() {
        assert_eq!(bounded_symbol_size(10.0), 15.0);
        assert_eq!(bounded_symbol_size(18.0), 18.0);
        assert_eq!(bounded_symbol_size(40.0), 22.0);
        assert_eq!(SELECTION_CONTROL_SIZE, 44.0);
    }

    /// The store's state with `surface_id` subscribed: 20 columns, the cursor at the origin.
    fn store_state(surface_id: &str, epoch: u64, rev: i64, rows: &[&str]) -> SurfaceState {
        SurfaceState {
            screen: TerminalScreen {
                rows: rows.iter().map(|r| (*r).to_owned()).collect(),
                cols: 20,
                cursor: CursorPos::new(0, 0),
                epoch,
                epoch_reason: EpochReason::FullSnapshot,
            },
            rev,
            subscribed: Some(surface_id.to_owned()),
            subscribed_workspace_id: Some("WS".to_owned()),
            input_status: InputStatus::Idle,
            subscription_error: None,
        }
    }

    fn surface(rows: &[&str]) -> TerminalSurface {
        TerminalSurface::from_store(&store_state("SF", 1, 1, rows))
    }

    #[test]
    fn epoch_bridges_drop_the_selection_on_a_new_grid_or_surface() {
        let mut shown = surface(&["hello world"]);
        let mut ui_state = TerminalUi::new(&shown, false, 0);
        let snapshot = shown.grid.selection_snapshot();
        let geometry = GridGeometry::new(8.0, 14.0);
        ui_state
            .controller
            .recognize_press(Point::new(20.0, 12.0), &snapshot, geometry);
        assert_eq!(ui_state.controller.phase(), SelectionPhase::Selecting);
        let before = ui_state.controller.epoch();

        // An ordinary revision keeps the selection.
        shown.rev = 2;
        ui_state.bridge_epochs(&shown);
        assert_eq!(ui_state.controller.phase(), SelectionPhase::Selecting);
        assert_eq!(ui_state.controller.epoch(), before);

        // A new surface drops it and moves to the next epoch.
        shown.sync(&store_state("OTHER", 2, 2, &[""]));
        ui_state.bridge_epochs(&shown);
        assert_eq!(ui_state.controller.phase(), SelectionPhase::Idle);
        assert!(ui_state.controller.epoch() > before);
    }

    /// One frame that replaces the grid, changes the surface, and moves the revision fires
    /// the bridges in Swift's order (`TerminalView.swift:174-183`): both epoch advances, then
    /// the revision. In another order the epoch change would reset the revision to 0.
    #[test]
    fn epoch_bridges_fire_in_swifts_order() {
        let mut shown = surface(&["hello"]);
        let mut ui_state = TerminalUi::new(&shown, false, 0);
        let before = ui_state.controller.epoch();
        let grid_epoch = shown.grid.selection_epoch_id();

        let mut other = store_state("OTHER", 2, 9, &["world"]);
        other.screen.cols = 30;
        shown.sync(&other);
        assert_ne!(shown.grid.selection_epoch_id(), grid_epoch);
        assert_eq!(shown.rev, 9);
        ui_state.bridge_epochs(&shown);

        assert_eq!(ui_state.controller.revision(), 9);
        assert_eq!(
            before.next().and_then(GridEpoch::next),
            Some(ui_state.controller.epoch())
        );
    }

    #[test]
    fn zoom_is_clamped_and_dismisses_the_selection() {
        let shown = surface(&["hello"]);
        let mut ui_state = TerminalUi::new(&shown, false, 0);
        assert_eq!(ui_state.font_size(), 8.0);
        assert_eq!(TerminalUi::new(&shown, true, 0).font_size(), 11.0);
        ui_state.zoom(2.0, 0.0);
        assert_eq!(ui_state.font_size(), 16.0);
        ui_state.zoom(10.0, 1.0);
        assert_eq!(ui_state.font_size(), 32.0);
        ui_state.zoom(0.01, 2.0);
        assert_eq!(ui_state.font_size(), 8.0);
        let snapshot = shown.grid.selection_snapshot();
        ui_state.controller.recognize_press(
            Point::new(20.0, 12.0),
            &snapshot,
            GridGeometry::new(8.0, 14.0),
        );
        // A frame without a zoom event changes nothing.
        ui_state.zoom(1.0, 3.0);
        assert_eq!(ui_state.controller.phase(), SelectionPhase::Selecting);
        ui_state.zoom(1.1, 3.1);
        assert_eq!(ui_state.controller.phase(), SelectionPhase::Idle);
    }

    /// `TerminalView.swift:184-203`: one gesture scales the font size it started at by the
    /// gesture's whole magnification, so zooming past the clamp and back lands where the
    /// fingers say, not where compounding the clamped size would.
    #[test]
    fn a_zoom_gesture_scales_its_anchor_by_the_total_magnification() {
        let shown = surface(&["hello"]);
        let mut ui_state = TerminalUi::new(&shown, false, 0);
        ui_state.zoom(2.0, 0.0);
        assert_eq!(ui_state.font_size(), 16.0);

        // A new gesture after the quiet period anchors at 16.
        let start = 1.0;
        ui_state.zoom(4.0, start);
        assert_eq!(ui_state.font_size(), 32.0, "clamped");
        ui_state.zoom(1.5 / 4.0, start + 0.1);
        assert_eq!(ui_state.font_size(), 24.0, "16 x 1.5");

        // After the quiet period the next event starts over from the current size.
        ui_state.zoom(0.5, start + 0.1 + ZOOM_QUIET_SECS + 0.01);
        assert_eq!(ui_state.font_size(), 12.0);
    }

    #[test]
    fn a_hostile_zoom_factor_is_ignored() {
        let shown = surface(&["hello"]);
        let mut ui_state = TerminalUi::new(&shown, false, 0);
        for factor in [f32::NAN, f32::INFINITY, 0.0, -2.0] {
            ui_state.zoom(factor, 0.0);
            assert_eq!(ui_state.font_size(), 8.0, "{factor}");
        }
    }

    #[test]
    fn each_grapheme_starts_at_the_columns_of_the_scalars_before_it() {
        assert_eq!(
            grapheme_columns("⎿ ● ", 4),
            Some(vec![(0, "⎿"), (1, " "), (2, "●"), (3, " ")])
        );
        // `e` and a combining acute are one grapheme in one column.
        assert_eq!(
            grapheme_columns("e\u{301}x", 2),
            Some(vec![(0, "e\u{301}"), (1, "x")])
        );
        // A flag is two regional indicators, two columns; the zero-width space takes none.
        assert_eq!(
            grapheme_columns("🇺🇸a\u{200B}", 3),
            Some(vec![(0, "🇺🇸"), (2, "a"), (3, "\u{200B}")])
        );
        // A producer span narrowed the wide `✅` to one column: the run merged it.
        assert_eq!(
            grapheme_columns("✅ok", 3),
            Some(vec![(0, "✅"), (1, "o"), (2, "k")])
        );
        assert_eq!(grapheme_columns("界", 2), None, "a wide glyph's run");
        assert_eq!(grapheme_columns("ab", 3), None);
        assert_eq!(grapheme_columns("a", 1), None, "nothing to place");
    }

    #[test]
    fn the_accessibility_value_is_the_first_rows_with_text() {
        let shown = surface(&["  one  ", "", "two", "3", "4", "5", "6", "seven"]);
        let controller = SelectionController::new(GridEpoch::INITIAL, 1);
        assert_eq!(
            accessibility_value(&shown.grid, &controller),
            "one\ntwo\n3\n4\n5"
        );
    }
}
