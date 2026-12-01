//! The app-window boilerplate: one spec declaring window + chrome, one
//! constructor doing what every nui app otherwise re-writes in `resumed()`.
//!
//! `AppWindowSpec` composes the shell's `WindowSpec` (size, decoration) with
//! the chrome's `ChromeSpec` (menu/title/captions/sidebar/status) and a
//! renderer backend preference. `create_primary` returns the pieces the app's
//! `ApplicationHandler` keeps: the window, renderer, and chrome — with the
//! reveal requested and the taskbar grouping installed. The winit event loop
//! stays in the app binary (nUI_rust direction until `nui::input` exists).

use std::sync::Arc;

use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use nui::{render::BackendKind, Renderer, Theme};
use nui::widgets::Color;

use crate::chrome::{Chrome, ChromeSpec};
use crate::window::{install_taskbar_group, WindowManager, WindowSpec};

/// Everything an nui app window needs, in one place.
#[derive(Clone, Debug)]
pub struct AppWindowSpec {
    /// Shell-level window fields (key, title, size, decoration).
    pub window: WindowSpec,
    /// Chrome layout (all parts on by default; opt out per field).
    pub chrome: ChromeSpec,
    /// Renderer preference (CPU default — safe on VRAM-starved machines).
    pub backend: BackendKind,
}

impl AppWindowSpec {
    /// Static specs need const construction; `ChromeSpec: Default` is not
    /// `const`, so apps usually build this in `main()` instead.
    pub fn new(key: &'static str, title: &'static str) -> Self {
        Self {
            window: WindowSpec {
                key,
                title,
                width: 1200.0,
                height: 820.0,
                min_width: 900.0,
                min_height: 600.0,
                undecorated: true,
            },
            chrome: ChromeSpec {
                title: Some(title.to_string()),
                ..ChromeSpec::default()
            },
            backend: BackendKind::Cpu,
        }
    }
}

/// The trio an app's `ApplicationHandler` holds for its primary window.
pub struct PrimaryWindow {
    pub window: Arc<Window>,
    pub renderer: Renderer,
    pub chrome: Chrome,
}

/// Reveal policy for the primary window. `Renderer::new` starts with a
/// pending reveal; `Cloaked` must cancel it BEFORE any present so the first
/// frame maps, uncloaks and focuses nothing — screenshot/capture runs stay
/// invisible for their whole lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryReveal {
    /// Reveal after the first presented frame (normal app launch).
    Immediate,
    /// Cancel the pending reveal; the window stays hidden + cloaked until the
    /// app explicitly reveals or paints it.
    Cloaked,
}

/// Create the primary app window from the spec: nui hidden-create renderer,
/// reveal handled per `reveal`, taskbar grouping installed. The app still
/// drives `RedrawRequested` / input events — this only replaces the
/// boilerplate window setup.
pub fn create_primary(
    event_loop: &ActiveEventLoop,
    spec: &AppWindowSpec,
    theme_base: Option<Color>,
    reveal: PrimaryReveal,
) -> PrimaryWindow {
    let base = theme_base.unwrap_or_else(|| Theme::dark(1.0).base);
    let attrs = WindowManager::build_window_attrs(&spec.window);
    let (window, mut renderer) = Renderer::new(event_loop, attrs, spec.backend, base);
    renderer.set_label(spec.window.key);
    match reveal {
        PrimaryReveal::Immediate => renderer.request_reveal(),
        PrimaryReveal::Cloaked => renderer.cloak_and_hide(),
    }
    install_taskbar_group(&window);
    let chrome = Chrome::new(spec.chrome.clone());
    PrimaryWindow {
        window,
        renderer,
        chrome,
    }
}
