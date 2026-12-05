//! Renders each setup page so its layout can be reviewed on its own.
//!
//! ```text
//! cargo run -p nui-shell --example setup_pages -- options out.png [w] [h] [--icon icon.png]
//! ```
//!
//! Pages: options, progress, done, error, uninstall.

use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use nui::{BackendKind, FontEngine, Rect, Renderer, Scene, TextSystem, Theme, Ui, UiState};
use nui_shell::png::Image;
use nui_shell::setup::spec::{FileType, SetupSpec};
use nui_shell::setup::ui::{
    draw_done, draw_error, draw_options, draw_progress, draw_uninstall, OptionsPage,
};
use nui_shell::{create_primary, AppWindowSpec, ChromeSpec, PrimaryReveal, WindowSpec};

static EXT: [&str; 3] = ["mp3", "m4a", "flac"];
static TYPES: [FileType; 1] = [FileType {
    group: "audio",
    description: "Audio File",
    icon: "audio.ico",
    extensions: &EXT,
}];

static SPEC: SetupSpec = SetupSpec {
    id: "Preview",
    display_name: "SoundApp R",
    description: "Native audio player for FFmpeg formats, tracker modules and MIDI",
    publisher: "David Renelt",
    exe: "soundapp_r.exe",
    instance_key: None,
    launch_after: false,
    update: None,
    file_types: &TYPES,
    settings_dir: None,
    predecessor: None,
    icon_png: None,
};

struct Preview {
    page: String,
    out: String,
    size: (u32, u32),
    options: OptionsPage,
    icon: Option<Image>,
    start_now: bool,
    keep_settings: bool,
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
                title: "Setup pages",
                width: self.size.0 as f64,
                height: self.size.1 as f64,
                min_width: 480.0,
                min_height: 380.0,
                undecorated: true,
            },
            chrome: ChromeSpec {
                menu: false,
                title: Some("Install SoundApp R".to_string()),
                minimize: false,
                maximize: false,
                close: true,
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
        for _ in 0..20 {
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
        if self.frames >= 22 {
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
        if let Some(icon) = self.icon.as_ref() {
            self.scene.set_image(icon.width, icon.height, icon.rgba.clone());
        }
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
            // The chrome owns the header; the content starts below it.
            let header = theme.header_height();
            let area = Rect::new(0.0, header, w as f32, (h as f32 - header).max(0.0));
            ui.scene.rect(0.0, 0.0, w as f32, header, theme.shade1);
            ui.text_clipped(
                nui::FontFace::Regular,
                ui.font_engine,
                "Install SoundApp R",
                theme.space(),
                header * 0.5 + theme.font_small() * 0.35,
                theme.font_small(),
                w as f32,
                theme.text,
            );
            match self.page.as_str() {
                "options" => {
                    draw_options(
                        &mut ui,
                        area,
                        &SPEC,
                        "0.2.9",
                        268_000_000,
                        &mut self.options,
                        None,
                        self.icon.as_ref(),
                    );
                }
                "progress" => {
                    let steps = [
                        ("Extract files", true),
                        ("Register file types", true),
                        ("Create shortcuts", false),
                        ("Register in Windows", false),
                    ];
                    draw_progress(&mut ui, area, "Installing SoundApp R 0.2.9", "Registering", 0.62, &steps);
                }
                "done" => {
                    draw_done(&mut ui, area, &SPEC, "0.2.9", true, &mut self.start_now);
                }
                "error" => {
                    let log = format!("Log: {}\\Preview-setup.log", std::env::temp_dir().display());
                    draw_error(
                        &mut ui,
                        area,
                        "The installation did not finish",
                        "The folder needs administrator rights. Choose a folder under your user profile.",
                        true,
                        &log,
                    );
                }
                "uninstall" => {
                    draw_uninstall(&mut ui, area, &SPEC, "0.2.9", &mut self.keep_settings, None);
                }
                other => panic!("unknown page '{other}'"),
            }
        }
        self.ui_state.end_frame();
        self.scene.finish_frame();
        self.frames += 1;
        if let Some(renderer) = &mut self.renderer {
            renderer.render(w, h, &self.scene, &mut self.text_sys, shot.as_deref());
        }
    }
}

/// `--icon <path>`: the app icon the real setup window would carry.
fn icon_flag(args: &[String]) -> Option<Image> {
    let at = args.iter().position(|a| a == "--icon")?;
    let path = &args[at + 1];
    let bytes = std::fs::read(path).expect("read icon");
    let mut image = nui_shell::png::decode(&bytes).expect("decode icon");
    image.bleed_transparent_rgb();
    Some(image)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        panic!("usage: setup_pages <options|progress|done|error|uninstall> <out.png> [w] [h] [--icon icon.png]");
    }
    let width = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(640);
    let height = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(480);
    let mut app = Preview {
        page: args[0].clone(),
        out: args[1].clone(),
        size: (width, height),
        options: OptionsPage::new(
            r"C:\Users\dave\AppData\Local\Programs\SoundApp R".to_string(),
        ),
        icon: icon_flag(&args),
        start_now: true,
        keep_settings: true,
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
