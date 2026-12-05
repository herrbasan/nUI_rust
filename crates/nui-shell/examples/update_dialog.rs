//! Renders the updater's dialog so its layout can be reviewed on its own.
//!
//! ```text
//! cargo run -p nui-shell --example update_dialog -- available out.png [width] [height]
//! ```
//!
//! States: available, downloading, ready, failed, uptodate.

use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use nui::{BackendKind, FontEngine, Rect, Renderer, Scene, TextSystem, Theme, Ui, UiState};
use nui_shell::update::{draw_update_dialog, Manifest, State};
use nui_shell::{
    create_primary, AppWindowSpec, ChromeSpec, PrimaryReveal, WindowSpec,
};

fn manifest() -> Manifest {
    Manifest {
        version: "0.2.9".to_string(),
        tag: "v0.2.9".to_string(),
        file: "SoundAppR-0.2.9-setup.exe".to_string(),
        sha256: "0".repeat(64),
        size: 102_800_000,
        install_size: 268_000_000,
    }
}

fn state_from(name: &str) -> State {
    match name {
        "available" => State::Available(manifest()),
        "downloading" => State::Downloading { manifest: manifest(), done: 47_000_000 },
        "ready" => State::Ready(manifest()),
        "failed" => State::Failed {
            message: "The download does not match its checksum. Try again.".to_string(),
            manual: true,
        },
        "uptodate" => State::UpToDate,
        other => panic!("unknown state '{other}'"),
    }
}

struct Preview {
    state: State,
    out: String,
    size: (u32, u32),
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    ui_state: UiState,
    scene: Scene,
    text_sys: TextSystem,
    frames: u32,
}

impl ApplicationHandler for Preview {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let spec = AppWindowSpec {
            window: WindowSpec {
                key: "preview",
                title: "Update dialog",
                width: self.size.0 as f64,
                height: self.size.1 as f64,
                min_width: 320.0,
                min_height: 240.0,
                undecorated: true,
            },
            chrome: ChromeSpec {
                menu: false,
                title: None,
                minimize: false,
                maximize: false,
                close: false,
                sidebar: false,
                status: false,
                band_color: None,
                full_bleed_pane: false,
                theme_toggle: false,
                actions: Vec::new(),
            },
            backend: BackendKind::Cpu,
        };
        let primary = create_primary(
            event_loop,
            &spec,
            Some(Theme::dark(1.0).base),
            PrimaryReveal::Cloaked,
        );
        let inner = primary.window.inner_size();
        self.size = (inner.width, inner.height);
        self.renderer = Some(primary.renderer);
        self.window = Some(primary.window.clone());
        // The dialog fades in over 0.3 s; paint a few frames so the capture
        // shows it settled.
        for _ in 0..24 {
            self.paint(None);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        self.paint(Some(self.out.clone()));
        // One capture is the whole job; leave rather than wait for a paint a
        // hidden window never receives.
        event_loop.exit();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => self.paint(None),
            WindowEvent::CloseRequested => event_loop.exit(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.frames >= 25 {
            event_loop.exit();
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                std::time::Instant::now() + std::time::Duration::from_millis(16),
            ));
        }
    }
}

impl Preview {
    fn paint(&mut self, shot: Option<String>) {
        let Some(window) = self.window.clone() else { return };
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        let rem = (16.0 * window.scale_factor() as f32).round();
        let theme = Theme::dark(rem);
        let bg = (theme.shade1.0, theme.shade1.1, theme.shade1.2);
        self.scene.clear_all(bg);
        self.ui_state.begin_frame();
        {
            let mut ui = Ui::new(
                &mut self.ui_state,
                &mut self.scene,
                &mut self.text_sys,
                FontEngine::Swash,
                theme,
            );
            ui.viewport = (w as f32, h as f32);
            // A hint of the app behind the dialog, so the backdrop reads.
            ui.scene.rounded_rect(
                theme.space(),
                theme.space(),
                (w as f32 - theme.space() * 2.0).max(0.0),
                (h as f32 - theme.space() * 2.0).max(0.0),
                theme.radius2(),
                theme.shade2,
                theme.border2,
                1.0,
            );
            draw_update_dialog(&mut ui, Rect::new(0.0, 0.0, w as f32, h as f32), &self.state, "0.2.8");
        }
        self.ui_state.end_frame();
        self.scene.finish_frame();
        self.frames += 1;
        if let Some(renderer) = &mut self.renderer {
            renderer.render(w, h, &self.scene, &mut self.text_sys, shot.as_deref());
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        panic!("usage: update_dialog <available|downloading|ready|failed|uptodate> <out.png> [w] [h]");
    }
    let width = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(640);
    let height = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(480);
    let mut app = Preview {
        state: state_from(&args[0]),
        out: args[1].clone(),
        size: (width, height),
        window: None,
        renderer: None,
        ui_state: UiState::new(),
        scene: Scene::new(),
        text_sys: TextSystem::new(),
        frames: 0,
    };
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    event_loop.run_app(&mut app).expect("run");
    println!("wrote {}", args[1]);
}
