//! Rendered snapshots of each screen, compared with PNGs under `tests/snapshots/`.
//!
//! They need a wgpu adapter (a GPU or a software Vulkan driver such as lavapipe), which CI
//! does not have, so they are ignored by default. Run them with
//! `cargo test -p cmux-remote --test snapshots -- --ignored`, and regenerate the PNGs with
//! `UPDATE_SNAPSHOTS=1` in front. Rendering is offscreen; no window opens.
//!
//! The comparison uses kittest's strict defaults, so a machine with a different GPU driver
//! may need to regenerate the PNGs before comparing its own changes.
//!
//! Like the app, the harness draws glyphs the bundled fonts lack (the demo terminal's
//! box-drawing and Hangul text) with system fonts, so the PNGs also depend on the fonts
//! installed.
//!
//! ACTIVE runs on the wired app in demo mode, so its terminal shows what the demo dispatch
//! sends; the other screens run on the plain shell with the fixed demo view model.

use cmux_remote::app::CmuxApp;
use cmux_remote::cli::Options;
use cmux_remote::theme;
use cmux_remote::views::splash;
use cmux_remote::wiring::WiredApp;
use eframe::egui;
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, HarnessBuilder, SnapshotResults};
use egui_system_font_provider::SystemFontProvider;
use std::sync::Arc;

mod support;

/// An iPhone-sized compact window.
const COMPACT: [f32; 2] = [430.0, 932.0];
/// A desktop-sized regular window.
const REGULAR: [f32; 2] = [1100.0, 760.0];

fn builder<S>(size: [f32; 2]) -> HarnessBuilder<S> {
    Harness::builder()
        .with_size(size)
        .with_pixels_per_point(2.0)
        .with_render_cursor(false)
        .allow_missing_glyphs()
        .with_context_setup(|ctx| {
            theme::install(ctx);
            ctx.add_font_provider(Arc::new(SystemFontProvider::new()));
        })
}

fn harness(size: [f32; 2], skip_splash: bool) -> Harness<'static, CmuxApp> {
    let options = Options { skip_splash };
    let app = CmuxApp::new(support::demo(), &options);
    builder(size).build_eframe(move |_| app)
}

/// The app in demo mode (the saved setting) on ACTIVE for agent-lab, once the demo inbox is
/// in, the first surface is painted and the battery has answered, so each picture shows the
/// same state. The directory holds the settings file until the harness is dropped.
fn active(size: [f32; 2]) -> (Harness<'static, WiredApp>, support::TempDir) {
    let dir = support::TempDir::new("snapshots");
    let launch = support::saved_demo_launch(&dir);
    let options = Options { skip_splash: true };
    // The terminal's scroll to the bottom, after the subscribe, animates for a few frames.
    let mut harness = builder(size)
        .with_max_steps(12)
        .build_eframe(move |cc| WiredApp::new(&cc.egui_ctx, &options, launch));
    // `bootstrapDemo` fills the inbox after 1.5 s.
    support::wait_until(&mut harness, "the demo inbox", |h| {
        let unread = &h.state().shell().vm.inbox.unread_by_workspace;
        ["WS-DEMO-1", "WS-DEMO-3", "WS-DEMO-5"]
            .iter()
            .all(|id| unread.contains_key(*id))
    });
    // Not `click`: its runs would start while ACTIVE's calls are out.
    harness.get_by_label("agent-lab").click();
    support::wait_until(&mut harness, "the first surface", |h| {
        let active = &h.state().shell().vm.active;
        active.surface.rev > 0
            && active.battery.percent.is_some()
            && h.state().pending_actions() == 0
    });
    harness.remove_cursor();
    harness.run();
    (harness, dir)
}

fn shell(size: [f32; 2]) -> Harness<'static, CmuxApp> {
    let mut harness = harness(size, true);
    harness.run();
    harness
}

/// Clicks the node with `label`, then moves the pointer away so hover states and the
/// cursor stay out of the picture.
fn click<S>(harness: &mut Harness<'static, S>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
    harness.remove_cursor();
    harness.run();
}

fn sizes() -> [(&'static str, [f32; 2]); 2] {
    [("compact", COMPACT), ("regular", REGULAR)]
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn splash() {
    let mut results = SnapshotResults::new();
    for (name, size) in sizes() {
        let mut harness = harness(size, false);
        // Stop on the frame that reveals READY. At the harness's 4 fps that is at most
        // 0.25 s after the last line (0.88 s), well before the cross-fade (1.30 s).
        for _ in 0..splash::line_count() {
            if harness.query_by_label_contains("READY").is_some() {
                break;
            }
            harness.step();
        }
        assert!(harness.state().splash_visible());
        results.add(harness.try_snapshot(format!("splash-{name}")));
    }
    results.unwrap();
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn workspaces() {
    let mut results = SnapshotResults::new();
    for (name, size) in sizes() {
        let mut harness = shell(size);
        results.add(harness.try_snapshot(format!("workspaces-{name}")));
    }
    results.unwrap();
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn workspaces_empty() {
    let mut harness = shell(COMPACT);
    harness.state_mut().vm.workspaces.workspaces.clear();
    harness.state_mut().vm.inbox = Default::default();
    harness.run();
    harness.snapshot("workspaces-empty-compact");
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn settings() {
    let mut results = SnapshotResults::new();
    for (name, size) in sizes() {
        let mut harness = shell(size);
        click(&mut harness, "Settings");
        results.add(harness.try_snapshot(format!("settings-{name}")));
        harness
            .get_by_label("[ UNPAIR THIS DEVICE ]")
            .scroll_to_me();
        harness.run();
        harness.remove_cursor();
        harness.run();
        results.add(harness.try_snapshot(format!("settings-bottom-{name}")));
    }
    results.unwrap();
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn new_workspace_dialog() {
    let mut harness = shell(COMPACT);
    click(&mut harness, "New workspace");
    harness.snapshot("dialog-new-workspace-compact");
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn close_workspace_dialog() {
    let mut results = SnapshotResults::new();
    for (name, size) in sizes() {
        let mut harness = shell(size);
        click(&mut harness, "Close workspace agent-lab");
        results.add(harness.try_snapshot(format!("dialog-close-workspace-{name}")));
    }
    results.unwrap();
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn active_and_drawer() {
    let mut results = SnapshotResults::new();
    for (name, size) in sizes() {
        let (mut harness, _dir) = active(size);
        harness.remove_cursor();
        harness.run();
        results.add(harness.try_snapshot(format!("active-{name}")));
        click(&mut harness, "Switch to live input mode");
        results.add(harness.try_snapshot(format!("active-live-{name}")));
        click(&mut harness, "Switch to command input mode");
        click(&mut harness, "Surfaces");
        results.add(harness.try_snapshot(format!("drawer-{name}")));
    }
    results.unwrap();
}

/// The terminal viewport is painted opaque black, sampled from the rendered pixels rather
/// than read from its `opaque-black` accessibility value: a point in the canvas's left
/// inset, where no text, cursor, or selection is drawn.
#[test]
#[ignore = "needs a wgpu adapter"]
fn the_terminal_viewport_paints_opaque_black() {
    for (name, size) in sizes() {
        let (mut harness, _dir) = active(size);
        let viewport = harness
            .get_by(|node| node.author_id() == Some("TerminalViewport"))
            .rect();
        let point = egui::pos2(viewport.left() + 4.0, viewport.center().y);
        let pixels_per_point = harness.ctx.pixels_per_point();
        let image = harness.render().unwrap_or_else(|error| panic!("{error}"));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (x, y) = (
            (point.x * pixels_per_point) as u32,
            (point.y * pixels_per_point) as u32,
        );
        assert_eq!(
            image.get_pixel(x, y).0,
            [0, 0, 0, 255],
            "{name} at {point:?}"
        );
    }
}

#[test]
#[ignore = "needs a wgpu adapter"]
fn inbox() {
    let mut harness = shell(COMPACT);
    click(&mut harness, "Inbox");
    harness.snapshot("inbox-compact");
}
