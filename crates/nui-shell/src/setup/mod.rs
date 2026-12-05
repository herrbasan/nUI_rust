//! The setup program. `run(spec)` is the whole `main` of a per-app setup
//! binary: it picks a mode from the command line, then either finishes an
//! uninstall without a window or drives the wizard.

pub mod install;
pub mod payload;
pub mod spec;
pub mod ui;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

use nui::{BackendKind, FontEngine, Rect, Renderer, Scene, TextSystem, Theme, Ui, UiState};

use self::install::{FlowError, Options, Receipt, UninstallOutcome};
use self::payload::Package;
use self::spec::SetupSpec;
use self::ui::{DoneAction, OptionsAction, OptionsPage, UninstallAction};
use crate::app_window::{create_primary, AppWindowSpec, PrimaryReveal};
use crate::chrome::{Chrome, ChromeSpec};
use crate::frame_ticker::{FramePacing, FrameTicker};
use crate::registration;
use crate::window::{drag_window_live, WindowSpec};

/// What the setup is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    /// First install, update or reinstall.
    Wizard,
    /// Remove an existing install from this folder.
    Uninstall { target: PathBuf, silent: bool },
    /// Second uninstall stage: no window.
    FinishUninstall { target: PathBuf, parent: u32 },
    /// Install without a window, for automated end-to-end runs.
    Install { target: PathBuf },
    /// Apply a downloaded update: wait for the running app, then swap.
    Apply { target: PathBuf, pid: Option<u32>, args: Vec<String> },
}

/// The page on screen.
enum Page {
    Options,
    Working,
    Done,
    Uninstall,
    Error { title: String, message: String, unchanged: bool },
}

/// What the user asked for in the current frame, acted on after the draw pass
/// releases its borrows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    None,
    Exit,
    StartInstall,
    Browse,
    Remove,
    CloseApp,
    Finish,
}

/// Progress from the worker thread.
struct Job {
    step: String,
    fraction: f32,
    finished: bool,
    install_result: Option<Result<Receipt, FlowError>>,
    uninstall_result: Option<Result<UninstallOutcome, FlowError>>,
}

impl Job {
    fn new() -> Self {
        Self {
            step: "Starting".to_string(),
            fraction: 0.0,
            finished: false,
            install_result: None,
            uninstall_result: None,
        }
    }
}

type SharedJob = Arc<Mutex<Job>>;

/// The steps the progress page lists, in order.
const STEPS: [&str; 4] =
    ["Extract files", "Register file types", "Create shortcuts", "Register in Windows"];

enum SetupEvent {
    FrameTick,
}

/// Decode the spec's icon. A bad icon is a build defect, not a reason to refuse
/// an install: it falls back to the placeholder tile and the log records why.
fn load_icon(spec: &SetupSpec) -> Option<crate::png::Image> {
    let bytes = spec.icon_png?;
    match crate::png::decode(bytes) {
        Ok(mut image) => {
            image.bleed_transparent_rgb();
            Some(image)
        }
        Err(why) => {
            install::log(spec, &format!("icon: {why}"));
            None
        }
    }
}

struct App {
    spec: &'static SetupSpec,
    mode: Mode,
    package: Option<Arc<Package>>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    chrome: Option<Chrome>,
    ticker: FrameTicker,
    ui_state: UiState,
    scene: Scene,
    text_sys: TextSystem,
    font_engine: FontEngine,
    size: (u32, u32),
    dark: bool,
    page: Page,
    options: OptionsPage,
    problem: Option<String>,
    start_now: bool,
    keep_settings: bool,
    job: Option<SharedJob>,
    version: String,
    /// The app icon, decoded once at startup.
    icon: Option<crate::png::Image>,
    /// The uninstall's second-stage copy, once the first stage has moved itself.
    moved_copy: Option<PathBuf>,
    screenshot: Option<String>,
    cloaked: bool,
    exit_after_paint: bool,
}

/// Start the setup program for `spec`.
pub fn run(spec: &'static SetupSpec) -> ! {
    let mode = parse_mode(spec);

    // The setup must not hold the folder it works in.
    set_current_dir_to_temp();

    if let Mode::FinishUninstall { target, parent } = &mode {
        install::finish_uninstall(target, *parent);
        std::process::exit(0);
    }

    let mut blocked: Option<(String, String)> = None;
    if registration::is_elevated() {
        blocked = Some((
            "Start without administrator rights".to_string(),
            "This setup installs for your user account only and must not run elevated. \
             Close it and start it normally."
                .to_string(),
        ));
    } else if !claim_setup_gate(spec) {
        blocked = Some((
            "Setup is already running".to_string(),
            "Another setup window is open. Finish or close it first.".to_string(),
        ));
    }

    let dark = !apps_use_light_theme();
    let (version, package) = match Package::split(&std::env::current_exe().unwrap_or_default()) {
        Ok(Some(p)) => (p.info.version.clone(), Some(Arc::new(p))),
        Ok(None) => (String::new(), None),
        Err(e) => {
            if blocked.is_none() {
                blocked = Some(("The setup file is damaged".to_string(), e));
            }
            (String::new(), None)
        }
    };

    // Headless modes, for automated end-to-end runs: no window, exit code tells
    // the story.
    match &mode {
        Mode::Install { target } => {
            let Some(package) = package.clone() else {
                eprintln!("the setup file carries no payload");
                std::process::exit(2);
            };
            let options = Options {
                file_types: !has_flag("--no-file-types"),
                start_menu: !has_flag("--no-shortcuts"),
                desktop: has_flag("--desktop-shortcut"),
            };
            let mut progress = |step: &str, fraction: f32| {
                println!("{step:<32} {:>3.0}%", fraction * 100.0)
            };
            match install::install(spec, target, options, &package, &mut progress) {
                Ok(receipt) => {
                    println!("installed {} {} into {}", spec.id, receipt.version, target.display());
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("{}", e.message);
                    std::process::exit(1);
                }
            }
        }
        Mode::Uninstall { target, silent: true } => {
            let copy = install::move_self_out(target).ok();
            let keep = has_flag("--keep-settings");
            let mut progress = |step: &str, _f: f32| println!("{step}");
            match install::uninstall(spec, target, keep, &mut progress) {
                Ok(outcome) => {
                    for left in &outcome.leftovers {
                        println!("left behind: {}", left.display());
                    }
                    if let Some(copy) = copy {
                        let _ = std::process::Command::new(&copy)
                            .arg("--finish-uninstall")
                            .arg(target)
                            .arg(std::process::id().to_string())
                            .spawn();
                    }
                    println!("uninstalled");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("{}", e.message);
                    std::process::exit(1);
                }
            }
        }
        Mode::Apply { target, pid, args } => {
            let mut progress = |step: &str, fraction: f32| {
                println!("{step:<34} {:>3.0}%", fraction * 100.0)
            };
            match install::apply_update(spec, target, *pid, args, &mut progress) {
                Ok(()) => {
                    println!("updated to {}", version);
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("{}", e.message);
                    // 1 = nothing changed, 2 = the update landed but a step
                    // after it did not.
                    std::process::exit(if e.unchanged { 1 } else { 2 });
                }
            }
        }
        _ => {}
    }

    let event_loop = EventLoop::<SetupEvent>::with_user_event()
        .build()
        .expect("the setup cannot create an event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let ticker = FrameTicker::start(FramePacing::FixedFps(60.0), move || {
        proxy.send_event(SetupEvent::FrameTick).is_ok()
    });

    let mut app = App {
        spec,
        mode,
        package,
        window: None,
        renderer: None,
        chrome: None,
        ticker,
        ui_state: UiState::new(),
        scene: Scene::new(),
        text_sys: TextSystem::new(),
        font_engine: FontEngine::Swash,
        size: (0, 0),
        dark,
        page: Page::Options,
        options: OptionsPage::new(default_target(spec)),
        problem: None,
        start_now: true,
        keep_settings: true,
        job: None,
        version,
        icon: load_icon(spec),
        moved_copy: None,
        screenshot: take_flag_value("--screenshot"),
        cloaked: has_flag("--screenshot"),
        exit_after_paint: false,
    };

    if let Some((title, message)) = blocked {
        app.page = Page::Error { title, message, unchanged: true };
    } else if matches!(app.mode, Mode::Uninstall { .. }) {
        app.page = Page::Uninstall;
    } else {
        app.refresh_target_state();
    }

    let mut app = app;
    event_loop.run_app(&mut app).expect("the setup event loop failed");
    std::process::exit(0)
}

impl App {
    /// Re-check the target so the options page can explain what is wrong.
    fn refresh_target_state(&mut self) {
        let target = PathBuf::from(self.options.target.trim());
        match install::validate_target(self.spec, &target) {
            Ok(()) => {
                self.problem = None;
                if let Ok(Some(receipt)) = install::read_receipt(&target) {
                    self.version = receipt.version;
                }
            }
            Err(e) => self.problem = Some(e.message().to_string()),
        }
    }

    fn start_install(&mut self) {
        let Some(package) = self.package.clone() else {
            self.page = Page::Error {
                title: "The setup file is damaged".to_string(),
                message: "This file carries no payload. Download it again.".to_string(),
                unchanged: true,
            };
            return;
        };
        let target = PathBuf::from(self.options.target.trim());
        let options = Options {
            file_types: self.options.file_types,
            start_menu: self.options.start_menu,
            desktop: self.options.desktop,
        };
        let job = Arc::new(Mutex::new(Job::new()));
        let shared = job.clone();
        let spec = self.spec;
        std::thread::spawn(move || {
            let mut progress = |step: &str, fraction: f32| {
                if let Ok(mut j) = shared.lock() {
                    j.step = step.to_string();
                    j.fraction = fraction;
                }
            };
            let result = install::install(spec, &target, options, &package, &mut progress);
            if let Ok(mut j) = shared.lock() {
                j.finished = true;
                j.install_result = Some(result);
            }
        });
        self.job = Some(job);
        self.page = Page::Working;
    }

    fn start_uninstall(&mut self) {
        let Mode::Uninstall { target, .. } = self.mode.clone() else {
            return;
        };
        // The running setup program is `app\setup.exe`; move it out of the tree
        // before the files are removed. A running exe can be moved, not deleted.
        if let Ok(copy) = install::move_self_out(&target) {
            self.moved_copy = Some(copy);
        }
        let keep = self.keep_settings;
        let job = Arc::new(Mutex::new(Job::new()));
        let shared = job.clone();
        let spec = self.spec;
        std::thread::spawn(move || {
            let mut progress = |step: &str, fraction: f32| {
                if let Ok(mut j) = shared.lock() {
                    j.step = step.to_string();
                    j.fraction = fraction;
                }
            };
            let result = install::uninstall(spec, &target, keep, &mut progress);
            if let Ok(mut j) = shared.lock() {
                j.finished = true;
                j.uninstall_result = Some(result);
            }
        });
        self.job = Some(job);
        self.page = Page::Working;
    }

    fn poll_job(&mut self) -> bool {
        let Some(job) = &self.job else { return false };
        let (finished, install_result, uninstall_result) = {
            let Ok(j) = job.lock() else { return false };
            (j.finished, j.install_result.clone(), j.uninstall_result.clone())
        };
        if !finished {
            return false;
        }
        self.job = None;
        match (install_result, uninstall_result) {
            (Some(Ok(receipt)), _) => {
                self.version = receipt.version;
                self.page = Page::Done;
            }
            (Some(Err(e)), _) => {
                self.page = Page::Error {
                    title: "The installation did not finish".to_string(),
                    message: e.message,
                    unchanged: e.unchanged,
                }
            }
            (_, Some(Ok(_))) => {
                self.finish_uninstall_stage();
            }
            (_, Some(Err(e))) => {
                self.page = Page::Error {
                    title: "The uninstall did not finish".to_string(),
                    message: e.message,
                    unchanged: e.unchanged,
                }
            }
            _ => {}
        }
        true
    }

    /// Start the second uninstall stage, then leave.
    fn finish_uninstall_stage(&mut self) {
        let Mode::Uninstall { target, .. } = self.mode.clone() else {
            return;
        };
        if let Some(copy) = self.moved_copy.clone() {
            let _ = std::process::Command::new(&copy)
                .arg("--finish-uninstall")
                .arg(&target)
                .arg(std::process::id().to_string())
                .spawn();
        }
        std::process::exit(0);
    }

    fn launch_app(&self) {
        if !self.spec.launch_after || !self.start_now {
            return;
        }
        let exe = PathBuf::from(self.options.target.trim())
            .join(install::APP_DIR)
            .join(self.spec.exe);
        if exe.exists() {
            let _ = std::process::Command::new(&exe).spawn();
        }
    }

    /// A press in the header: controls go to the UI, the empty middle drags.
    fn header_press(&mut self) -> bool {
        let Some(window) = &self.window else { return false };
        let (w, h) = self.size;
        let rem = (16.0 * window.scale_factor() as f32).round();
        let (pw, ph) = (w as f32, h as f32);
        let cursor = self.ui_state.cursor;
        let Some(chrome) = &self.chrome else { return false };
        if chrome.over_control(cursor, pw, ph, rem) {
            return false;
        }
        if chrome.in_drag_zone(cursor, pw, ph, rem) {
            drag_window_live(window);
            return true;
        }
        false
    }
}

impl ApplicationHandler<SetupEvent> for App {
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: SetupEvent) {
        match event {
            SetupEvent::FrameTick => {
                if self.ui_state.is_animating() {
                    if self.cloaked {
                        self.render();
                    } else if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
                // Ack last so a frame cannot pile up behind the one in flight.
                self.ticker.ack_tick();
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let title: &'static str = Box::leak(
            match &self.mode {
                Mode::Uninstall { .. } => format!("Remove {}", self.spec.display_name),
                _ => format!("Install {}", self.spec.display_name),
            }
            .into_boxed_str(),
        );
        let spec = AppWindowSpec {
            window: WindowSpec {
                key: "setup",
                title,
                width: 720.0,
                height: 540.0,
                min_width: 560.0,
                min_height: 420.0,
                undecorated: true,
            },
            chrome: ChromeSpec {
                menu: false,
                title: Some(title.to_string()),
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
        let reveal = if self.cloaked { PrimaryReveal::Cloaked } else { PrimaryReveal::Immediate };
        let base = if self.dark { Theme::dark(1.0).base } else { Theme::light(1.0).base };
        let primary = create_primary(event_loop, &spec, Some(base), reveal);
        let size = primary.window.inner_size();
        self.size = (size.width, size.height);
        self.renderer = Some(primary.renderer);
        self.chrome = Some(primary.chrome);
        self.window = Some(primary.window.clone());
        if self.cloaked {
            // A hidden window is never sent WM_PAINT, so paint this frame here:
            // the capture is the only purpose of a cloaked run.
            self.render();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.size = (size.width, size.height);
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::Focused(focused) => {
                if let Some(chrome) = &mut self.chrome {
                    chrome.state.focused = focused;
                }
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.ui_state.cursor = (position.x as f32, position.y as f32);
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => match state {
                ElementState::Pressed => {
                    if !self.header_press() {
                        self.ui_state.on_mouse_press();
                    }
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                ElementState::Released => {
                    self.ui_state.on_mouse_release();
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
            },
            WindowEvent::KeyboardInput {
                event: KeyEvent {
                    logical_key: Key::Named(NamedKey::Escape),
                    state: ElementState::Pressed,
                    ..
                },
                ..
            } => event_loop.exit(),
            WindowEvent::RedrawRequested => self.render(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_job();
        if self.exit_after_paint {
            event_loop.exit();
            return;
        }

        // Checkboxes and buttons animate after the input event that caused the
        // redraw. Without this clock the first frame is all the user sees until
        // the cursor moves again. Parked when settled: no idle timer or CPU.
        self.ticker.set_active(self.ui_state.is_animating());

        if self.job.is_some() {
            // Progress arrives from another thread; look again shortly.
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                std::time::Instant::now() + std::time::Duration::from_millis(33),
            ));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

// --- start-up helpers ------------------------------------------------------

fn has_flag(flag: &str) -> bool {
    std::env::args().skip(1).any(|a| a == flag)
}

fn take_flag_value(flag: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == flag {
            return args.next();
        }
    }
    None
}

fn parse_mode(spec: &SetupSpec) -> Mode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |flag: &str| -> Option<PathBuf> {
        args.iter().position(|a| a == flag).and_then(|at| args.get(at + 1)).map(PathBuf::from)
    };
    if let Some(at) = args.iter().position(|a| a == "--finish-uninstall") {
        let target = args.get(at + 1).map(PathBuf::from);
        let parent = args.get(at + 2).and_then(|p| p.parse().ok()).unwrap_or(0);
        return Mode::FinishUninstall { target: target.unwrap_or_default(), parent };
    }
    if let Some(target) = after("--install") {
        return Mode::Install { target };
    }
    if let Some(target) = after("--apply") {
        let pid = args
            .iter()
            .position(|a| a == "--wait-pid")
            .and_then(|at| args.get(at + 1))
            .and_then(|p| p.parse().ok());
        let args = args
            .iter()
            .position(|a| a == "--launch-args")
            .and_then(|at| args.get(at + 1))
            .and_then(|text| crate::json::parse(text).ok())
            .and_then(|value| {
                value.as_arr().map(|items| {
                    items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
                })
            })
            .unwrap_or_default();
        return Mode::Apply { target, pid, args };
    }
    if args.iter().any(|a| a == "--uninstall") {
        let target = after("--uninstall")
            .or_else(|| crate::registration::find_install(spec).ok().flatten());
        return Mode::Uninstall { target: target.unwrap_or_default(), silent: has_flag("--silent") };
    }
    Mode::Wizard
}

fn default_target(spec: &SetupSpec) -> String {
    crate::registration::find_install(spec).ok().flatten()
        .or_else(|| registration::default_target(spec).ok())
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

/// The setup must not hold the folder it is started from.
fn set_current_dir_to_temp() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetCurrentDirectoryW(path: *const u16) -> i32;
    }
    use std::os::windows::ffi::OsStrExt as _;
    let temp = std::env::temp_dir();
    let wide: Vec<u16> =
        std::ffi::OsStr::new(temp.as_os_str()).encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is a null-terminated path to an existing folder.
    unsafe {
        SetCurrentDirectoryW(wide.as_ptr());
    }
}

/// The setup's own gate, so two windows cannot work at once.
fn claim_setup_gate(spec: &SetupSpec) -> bool {
    let key = format!("nui-setup-{}", spec.id);
    crate::single_instance::claim(&key).unwrap_or(true)
}

fn apps_use_light_theme() -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt as _;
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            key: isize,
            sub: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut u8,
            len: *mut u32,
        ) -> u32;
    }
    const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x10;
    let wide = |s: &str| -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() };
    let sub = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = wide("AppsUseLightTheme");
    let mut data = 0u32;
    let mut len = 4u32;
    // SAFETY: `data` is a DWORD and `len` says so.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut u8,
            &mut len,
        )
    };
    rc == 0 && data != 0
}

// --- painting --------------------------------------------------------------

impl App {
    fn render(&mut self) {
        let Some(window) = self.window.clone() else { return };
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        if self.renderer.is_none() {
            return;
        }
        let rem = (16.0 * window.scale_factor() as f32).round();
        let theme = if self.dark { Theme::dark(rem) } else { Theme::light(rem) };
        let bg = if theme.dark {
            (theme.shade1.0, theme.shade1.1, theme.shade1.2)
        } else {
            (theme.shade2.0, theme.shade2.1, theme.shade2.2)
        };
        self.scene.clear_all(bg);
        self.ui_state.begin_frame();

        // Read the worker's progress before the draw pass borrows the UI state.
        let (job_step, job_fraction) = match &self.job {
            Some(job) => match job.lock() {
                Ok(j) => (j.step.clone(), j.fraction),
                Err(_) => (String::new(), 0.0),
            },
            None => (String::new(), 0.0),
        };
        let payload_bytes = self.package.as_ref().map(|p| p.info.total_size).unwrap_or(0);
        let version = self.version.clone();
        let running = match &self.mode {
            Mode::Uninstall { target, .. } => {
                let exe = target.join(install::APP_DIR).join(self.spec.exe);
                install::running_pids_by_image(&exe).first().copied()
            }
            _ => None,
        };

        let mut action = Action::None;
        {
            let mut ui = Ui::new(
                &mut self.ui_state,
                &mut self.scene,
                &mut self.text_sys,
                self.font_engine,
                theme,
            );
            ui.viewport = (w as f32, h as f32);
            let Some(chrome) = self.chrome.as_mut() else { return };
            let frame = chrome.draw(&mut ui, w as f32, h as f32, None);
            let (cx, cy, cw, ch) = frame.content;
            let area = Rect::new(cx, cy, cw, ch);
            if frame.close_clicked {
                action = Action::Exit;
            }
            if action == Action::None {
                // One image per scene: the icon goes up before any page draws.
                if let Some(icon) = self.icon.as_ref() {
                    ui.scene.set_image(icon.width, icon.height, icon.rgba.clone());
                }
                action = match &self.page {
                    Page::Options => match ui::draw_options(
                        &mut ui,
                        area,
                        self.spec,
                        &version,
                        payload_bytes,
                        &mut self.options,
                        self.problem.as_deref(),
                        self.icon.as_ref(),
                    ) {
                        OptionsAction::Install => Action::StartInstall,
                        OptionsAction::Cancel => Action::Exit,
                        OptionsAction::Browse => Action::Browse,
                        OptionsAction::None => Action::None,
                    },
                    Page::Working => {
                        let current = step_index(&job_step);
                        let done: Vec<(&str, bool)> = STEPS
                            .iter()
                            .enumerate()
                            .map(|(i, name)| (*name, i < current))
                            .collect();
                        let title = format!("{} {}", self.spec.display_name, version);
                        ui::draw_progress(&mut ui, area, &title, &job_step, job_fraction, &done);
                        Action::None
                    }
                    Page::Done => match ui::draw_done(
                        &mut ui,
                        area,
                        self.spec,
                        &version,
                        self.options.file_types,
                        &mut self.start_now,
                    ) {
                        DoneAction::Finish => Action::Finish,
                        DoneAction::None => Action::None,
                    },
                    Page::Uninstall => match ui::draw_uninstall(
                        &mut ui,
                        area,
                        self.spec,
                        &version,
                        &mut self.keep_settings,
                        running,
                    ) {
                        UninstallAction::Remove => Action::Remove,
                        UninstallAction::Cancel => Action::Exit,
                        UninstallAction::CloseApp => Action::CloseApp,
                        UninstallAction::None => Action::None,
                    },
                    Page::Error { title, message, unchanged } => {
                        let log = format!(
                            "Log: {}",
                            std::env::temp_dir()
                                .join(format!("{}-setup.log", self.spec.id))
                                .display()
                        );
                        if ui::draw_error(&mut ui, area, title, message, *unchanged, &log) {
                            Action::Exit
                        } else {
                            Action::None
                        }
                    }
                };
            }
        }
        self.ui_state.end_frame();
        self.scene.finish_frame();

        match action {
            Action::Exit => self.exit_after_paint = true,
            Action::StartInstall => self.start_install(),
            Action::Remove => self.start_uninstall(),
            Action::CloseApp => {
                if let Some(pid) = running {
                    install::terminate(pid);
                }
            }
            Action::Finish => {
                self.launch_app();
                self.exit_after_paint = true;
            }
            Action::Browse => {
                let owner = self.window.as_ref().map(hwnd_of).unwrap_or(0);
                if let Some(dir) = browse_for_folder(owner) {
                    self.options.target = dir.display().to_string();
                    self.refresh_target_state();
                }
            }
            Action::None => {}
        }

        let shot = self.screenshot.take();
        if let Some(renderer) = &mut self.renderer {
            renderer.render(w, h, &self.scene, &mut self.text_sys, shot.as_deref());
        }
        if self.cloaked && shot.is_some() {
            // A cloaked capture run has no window to close; one frame is the job.
            self.exit_after_paint = true;
        }
    }
}

/// Which of `STEPS` the worker is on, from its progress label.
fn step_index(step: &str) -> usize {
    match step {
        "Preparing" | "Starting" | "Extracting files" => 0,
        "Registering" => 1,
        "Finishing" => 3,
        "Done" => 4,
        _ => 0,
    }
}

fn hwnd_of(window: &Arc<Window>) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as isize,
        _ => 0,
    }
}

/// The Explorer folder picker, in its function form (no COM vtables).
fn browse_for_folder(owner: isize) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt as _;

    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: isize,
        pidl_root: *const u8,
        display_name: *mut u16,
        title: *const u16,
        flags: u32,
        callback: *const (),
        lparam: isize,
        image: i32,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHBrowseForFolderW(info: *mut BrowseInfoW) -> *const u8;
        fn SHGetPathFromIDListW(pidl: *const u8, path: *mut u16) -> i32;
    }

    const BIF_RETURNONLYFSDIRS: u32 = 0x0001;
    const BIF_EDITBOX: u32 = 0x0010;
    const BIF_NEWDIALOGSTYLE: u32 = 0x0040;

    let title: Vec<u16> = std::ffi::OsStr::new("Choose the install folder")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut display = [0u16; 260];
    let mut info = BrowseInfoW {
        hwnd_owner: owner,
        pidl_root: std::ptr::null(),
        display_name: display.as_mut_ptr(),
        title: title.as_ptr(),
        flags: BIF_RETURNONLYFSDIRS | BIF_EDITBOX | BIF_NEWDIALOGSTYLE,
        callback: std::ptr::null(),
        lparam: 0,
        image: 0,
    };
    // SAFETY: `info` is a valid BROWSEINFOW; the returned PIDL is freed below.
    let pidl = unsafe { SHBrowseForFolderW(&mut info) };
    if pidl.is_null() {
        return None;
    }
    let mut path = [0u16; 1024];
    // SAFETY: `path` has room for a long path; `pidl` came from the call above.
    let ok = unsafe { SHGetPathFromIDListW(pidl, path.as_mut_ptr()) };
    crate::registration::co_task_mem_free(pidl as *const ());
    if ok == 0 {
        return None;
    }
    let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    Some(PathBuf::from(String::from_utf16_lossy(&path[..len])))
}
