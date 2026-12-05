//! The app-side updater: check a GitHub release, download it, hand over to the
//! setup program. `docs/spec-setup.md` §9 defines the flow.
//!
//! The app creates one `Controller` at start-up, asks it for frames, draws its
//! dialog, and lets it end the process when an update is to be applied.

pub mod http;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nui::{ButtonVariant, FontFace, Rect, Ui};

use crate::json::{self, Json};
use crate::setup::install;
use crate::setup::spec::{SetupSpec, UpdateSource};

/// How long after the first frame the automatic check runs.
const AUTO_CHECK_DELAY: Duration = Duration::from_secs(2);
/// A manifest read is quick; a stuck connection must not hold the thread.
const CHECK_TIMEOUT_MS: i32 = 10_000;
/// The package is large; one slow read is not a failure.
const DOWNLOAD_TIMEOUT_MS: i32 = 120_000;

/// `latest.json`, as published on the release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub tag: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
    pub install_size: u64,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let v = json::parse(text).map_err(|e| format!("latest.json: {e}"))?;
        let text_of = |key: &str| {
            v.get(key)
                .and_then(Json::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("latest.json has no '{key}'"))
        };
        let file = text_of("file")?;
        // The name becomes a path; nothing else is allowed in it.
        let safe = !file.is_empty()
            && file
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !safe {
            return Err(format!("latest.json names an unusable file '{file}'"));
        }
        let sha = text_of("sha256")?;
        if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("latest.json has a malformed checksum".to_string());
        }
        Ok(Self {
            version: text_of("version")?,
            tag: text_of("tag")?,
            file,
            sha256: sha.to_lowercase(),
            size: v.get("size").and_then(Json::as_i64).unwrap_or(0).max(0) as u64,
            install_size: v.get("install_size").and_then(Json::as_i64).unwrap_or(0).max(0) as u64,
        })
    }

    /// The JSON this manifest was read from, for `update\ready.json`.
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            Json::str("version", self.version.clone()),
            Json::str("tag", self.tag.clone()),
            Json::str("file", self.file.clone()),
            Json::str("sha256", self.sha256.clone()),
            Json::int("size", self.size as i64),
            Json::int("install_size", self.install_size as i64),
        ])
    }
}

/// `true` when `remote` is a later release than `local`.
///
/// Numbers compare as numbers; a pre-release (`1.2.3-beta.1`) is older than its
/// release. A version that does not parse counts as "no update".
pub fn is_newer(remote: &str, local: &str) -> bool {
    let Some((remote_core, remote_pre)) = split_version(remote) else {
        return false;
    };
    let Some((local_core, local_pre)) = split_version(local) else {
        return false;
    };
    match remote_core.cmp(&local_core) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        // Same numbers: a release is newer than a pre-release of it.
        std::cmp::Ordering::Equal => remote_pre.is_none() && local_pre.is_some(),
    }
}

fn split_version(version: &str) -> Option<([u32; 3], Option<&str>)> {
    let version = version.trim().trim_start_matches('v');
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let mut parts = core.split('.');
    let mut numbers = [0u32; 3];
    for slot in numbers.iter_mut() {
        *slot = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((numbers, pre))
}

/// What the updater is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Checking { manual: bool },
    Available(Manifest),
    Downloading { manifest: Manifest, done: u64 },
    Ready(Manifest),
    Failed { message: String, manual: bool },
    /// A check finished and there is nothing newer.
    UpToDate,
}

impl State {
    fn is_busy(&self) -> bool {
        matches!(self, State::Checking { .. } | State::Downloading { .. })
    }

    fn manifest(&self) -> Option<&Manifest> {
        match self {
            State::Available(m) | State::Ready(m) => Some(m),
            State::Downloading { manifest, .. } => Some(manifest),
            _ => None,
        }
    }
}

/// A named mutex the updater holds only while it tidies up, so it never works
/// while a setup program does. Released on drop.
struct Gate(isize);

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attributes: *const std::ffi::c_void, owner: i32, name: *const u16) -> isize;
    fn CloseHandle(handle: isize) -> i32;
    fn GetLastError() -> u32;
}

const ERROR_ALREADY_EXISTS: u32 = 183;

impl Gate {
    /// `Some` when no setup program is running.
    fn acquire(spec: &SetupSpec) -> Option<Self> {
        let name: Vec<u16> = format!("Local\\nui-setup-{}", spec.id)
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: a named mutex with a null security descriptor.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle == 0 {
            return None;
        }
        // SAFETY: reading the error of the call above.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // A setup program holds it; stand down.
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Self(handle))
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateMutexW` and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Something a worker thread produced.
enum WorkerResult {
    Check(Result<Option<Manifest>, String>),
    Download { manifest: Manifest, result: Result<(), String> },
}

struct Worker {
    done: bool,
    result: Option<WorkerResult>,
    downloaded: u64,
}

impl Worker {
    fn new() -> Self {
        Self { done: false, result: None, downloaded: 0 }
    }
}

type SharedWorker = Arc<Mutex<Worker>>;

/// The app-side updater.
pub struct Controller {
    /// The folder holding `app\` and `install.json`.
    target: PathBuf,
    repo: &'static str,
    /// Overrides the release URLs, for an end-to-end test against a local
    /// server (`NUI_UPDATE_BASE`). Unset in normal use.
    base: Option<String>,
    state: State,
    worker: Option<SharedWorker>,
    auto_check_due: Option<Instant>,
    dialog: bool,
    exit_requested: bool,
    launch_args: Vec<String>,
    installed_version: String,
}

impl Controller {
    /// `None` when this build cannot update itself: not installed, no update
    /// source, or a differently named executable (a test harness).
    ///
    /// A ready update is handed over here, before any window is created.
    pub fn new(spec: &'static SetupSpec, launch_args: Vec<String>) -> Option<Self> {
        let repo = match spec.update.as_ref()? {
            UpdateSource::Github { repo } => *repo,
        };
        let exe = std::env::current_exe().ok()?;
        if !exe.file_name()?.to_str()?.eq_ignore_ascii_case(spec.exe) {
            return None;
        }
        let app_dir = exe.parent()?;
        if app_dir.file_name()?.to_str()? != install::APP_DIR {
            return None;
        }
        let target = app_dir.parent()?.to_path_buf();
        let receipt = install::read_receipt(&target).ok()??;
        if receipt.id != spec.id {
            return None;
        }

        let mut controller = Self {
            target,
            repo,
            base: std::env::var("NUI_UPDATE_BASE").ok().filter(|b| !b.is_empty()),
            state: State::Idle,
            worker: None,
            auto_check_due: Some(Instant::now() + AUTO_CHECK_DELAY),
            dialog: false,
            exit_requested: false,
            launch_args,
            installed_version: receipt.version,
        };

        // Tidy up, but only when no setup program is working. Every step is a
        // file operation: the registry belongs to the setup program.
        if let Some(_gate) = Gate::acquire(spec) {
            controller.cleanup();
            controller.hand_over_ready_update();
        }
        Some(controller)
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn installed_version(&self) -> &str {
        &self.installed_version
    }

    /// `true` once an update has been handed to the setup program: the app must
    /// save and exit.
    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    /// Keep the frame loop alive: a download needs frames for its progress.
    pub fn is_animating(&self) -> bool {
        self.state.is_busy()
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog
    }

    fn update_dir(&self) -> PathBuf {
        self.target.join("update")
    }

    /// Remove what an interrupted run left. Only when `app\` exists is a
    /// pending receipt promoted; otherwise the update never completed and both
    /// halves of it go.
    fn cleanup(&mut self) {
        let app = self.target.join(install::APP_DIR);
        let app_new = self.target.join("app.new");
        let pending = self.target.join("install.pending.json");
        if app_new.exists() {
            let _ = std::fs::remove_dir_all(&app_new);
            let _ = std::fs::remove_file(&pending);
        } else if app.exists() && pending.exists() {
            let _ = std::fs::rename(&pending, self.target.join("install.json"));
        }
        let _ = std::fs::remove_dir_all(self.target.join("app.old"));
        let update = self.update_dir();
        if update.exists() && !update.join("ready.json").exists() {
            let _ = std::fs::remove_dir_all(&update);
        }
    }

    /// Apply an update that was downloaded on an earlier run.
    fn hand_over_ready_update(&mut self) {
        let ready = self.update_dir().join("ready.json");
        let Ok(text) = std::fs::read_to_string(&ready) else {
            return;
        };
        let Ok(manifest) = Manifest::parse(&text) else {
            let _ = std::fs::remove_file(&ready);
            return;
        };
        let file = self.update_dir().join(&manifest.file);
        // A checksum mismatch means the download cannot be trusted: drop it and
        // let the next check offer the update again.
        if crate::hash::hex(&read_or_empty(&file)) != manifest.sha256 {
            let _ = std::fs::remove_file(&ready);
            let _ = std::fs::remove_file(&file);
            return;
        }
        if self.spawn_apply(&file) {
            self.exit_requested = true;
        }
    }

    /// Start the downloaded setup program, which waits for this process.
    fn spawn_apply(&self, setup: &Path) -> bool {
        let mut command = std::process::Command::new(setup);
        command
            .arg("--apply")
            .arg(&self.target)
            .arg("--wait-pid")
            .arg(std::process::id().to_string());
        if !self.launch_args.is_empty() {
            let args = Json::Arr(self.launch_args.iter().cloned().map(Json::Str).collect());
            command.arg("--launch-args").arg(args.dump());
        }
        command.current_dir(std::env::temp_dir());
        command.spawn().is_ok()
    }

    /// Ask for a check. `manual` makes the outcome visible either way.
    pub fn check(&mut self, manual: bool) {
        if self.state.is_busy() {
            return;
        }
        self.state = State::Checking { manual };
        let url = match &self.base {
            Some(base) => format!("{base}/latest.json"),
            None => latest_url(self.repo),
        };
        let installed = self.installed_version.clone();
        let worker = Arc::new(Mutex::new(Worker::new()));
        let shared = worker.clone();
        std::thread::spawn(move || {
            let result = http::get(&url, CHECK_TIMEOUT_MS, |_, _| {})
                .map_err(|e| e)
                .and_then(|response| {
                    if response.status != 200 {
                        return Err(format!("latest.json is not published ({})", response.status));
                    }
                    let text = String::from_utf8(response.body)
                        .map_err(|_| "latest.json is not text".to_string())?;
                    Manifest::parse(&text)
                })
                .map(|manifest| if is_newer(&manifest.version, &installed) { Some(manifest) } else { None });
            if let Ok(mut w) = shared.lock() {
                w.done = true;
                w.result = Some(WorkerResult::Check(result));
            }
        });
        self.worker = Some(worker);
    }

    /// Download the manifest's file into `update\`.
    pub fn download(&mut self, manifest: Manifest) {
        if self.state.is_busy() {
            return;
        }
        self.state = State::Downloading { manifest: manifest.clone(), done: 0 };
        let url = match &self.base {
            Some(base) => format!("{base}/{}", manifest.file),
            None => asset_url(self.repo, &manifest.tag, &manifest.file),
        };
        let dir = self.update_dir();
        let worker = Arc::new(Mutex::new(Worker::new()));
        let shared = worker.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                let dest = dir.join(&manifest.file);
                let bytes = http::download(&url, &dest, DOWNLOAD_TIMEOUT_MS, |done, _| {
                    if let Ok(mut w) = shared.lock() {
                        w.downloaded = done;
                    }
                })?;
                if bytes != manifest.size && manifest.size != 0 {
                    return Err(format!("downloaded {bytes} of {} bytes", manifest.size));
                }
                if crate::hash::hex(&read_or_empty(&dest)) != manifest.sha256 {
                    let _ = std::fs::remove_file(&dest);
                    return Err("the download does not match its checksum".to_string());
                }
                let ready = dir.join("ready.json");
                std::fs::write(&ready, manifest.to_json().dump())
                    .map_err(|e| format!("cannot write {}: {e}", ready.display()))?;
                Ok(())
            })();
            if let Ok(mut w) = shared.lock() {
                w.done = true;
                w.result = Some(WorkerResult::Download { manifest, result });
            }
        });
        self.worker = Some(worker);
    }

    /// The verified setup file, when there is one.
    fn ready_file(&self) -> Option<(Manifest, PathBuf)> {
        let manifest = match &self.state {
            State::Ready(m) => m.clone(),
            _ => return None,
        };
        let path = self.update_dir().join(&manifest.file);
        Some((manifest, path))
    }

    /// Verify and hand over the downloaded update. `true` when the app must
    /// exit for the update to install.
    pub fn apply_now(&mut self) -> bool {
        let Some((manifest, path)) = self.ready_file() else {
            return false;
        };
        // Check before the app exits, so a broken file never costs the user
        // their session for nothing.
        if crate::hash::hex(&read_or_empty(&path)) != manifest.sha256 {
            self.state = State::Failed {
                message: "The downloaded update does not match its checksum. Try again.".to_string(),
                manual: true,
            };
            return false;
        }
        if let Some(free) = free_bytes(&self.target) {
            let needed = manifest.install_size + manifest.install_size / 10;
            if free < needed {
                self.state = State::Failed {
                    message: format!(
                        "Not enough space: need {} MB more.",
                        (needed - free) / (1024 * 1024)
                    ),
                    manual: true,
                };
                return false;
            }
        }
        if !self.spawn_apply(&path) {
            self.state = State::Failed {
                message: "The setup program could not be started.".to_string(),
                manual: true,
            };
            return false;
        }
        self.exit_requested = true;
        true
    }

    /// Keep `update\` for the next start instead of installing now.
    pub fn apply_next_start(&mut self) {
        self.dialog = false;
    }

    /// Advance the timers and collect worker results. Returns `true` when
    /// something changed and the caller should repaint.
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if let Some(due) = self.auto_check_due {
            if Instant::now() >= due {
                self.auto_check_due = None;
                self.check(false);
                changed = true;
            }
        }
        let Some(worker) = self.worker.as_ref() else {
            return changed;
        };
        let (done, has_result, downloaded) = {
            let Ok(w) = worker.lock() else { return changed };
            (w.done, w.result.is_some(), w.downloaded)
        };
        if !done {
            if let State::Downloading { ref mut done, .. } = self.state {
                if *done != downloaded {
                    *done = downloaded;
                    changed = true;
                }
            }
            return changed;
        }
        let _ = has_result;
        let taken = {
            let Ok(mut w) = worker.lock() else { return changed };
            w.result.take()
        };
        self.worker = None;
        match taken {
            Some(WorkerResult::Check(Ok(Some(manifest)))) => {
                self.state = State::Available(manifest);
                self.dialog = true;
            }
            Some(WorkerResult::Check(Ok(None))) => {
                let manual = matches!(self.state, State::Checking { manual: true });
                self.state = if manual { State::UpToDate } else { State::Idle };
                self.dialog = manual;
            }
            Some(WorkerResult::Check(Err(message))) => {
                let manual = matches!(self.state, State::Checking { manual: true });
                self.state = State::Failed { message, manual };
                self.dialog = manual;
            }
            Some(WorkerResult::Download { manifest, result: Ok(()) }) => {
                self.state = State::Ready(manifest);
                self.dialog = true;
            }
            Some(WorkerResult::Download { result: Err(message), .. }) => {
                self.state = State::Failed { message, manual: true };
                self.dialog = true;
            }
            None => {}
        }
        self.apply_test_mode();
        true
    }

    /// `NUI_UPDATE_TEST=download|apply`: act without the dialog, so the whole
    /// pipeline can be exercised without a click. Never set in normal use.
    fn apply_test_mode(&mut self) {
        let mode = std::env::var("NUI_UPDATE_TEST").unwrap_or_default();
        match (&self.state, mode.as_str()) {
            (State::Available(_), "download") | (State::Available(_), "apply") => {
                if let Some(manifest) = self.state.manifest().cloned() {
                    self.download(manifest);
                }
            }
            (State::Ready(_), "apply") => {
                self.apply_now();
            }
            _ => {}
        }
    }
}

fn latest_url(repo: &str) -> String {
    format!("https://github.com/{repo}/releases/latest/download/latest.json")
}

fn asset_url(repo: &str, tag: &str, file: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{tag}/{file}")
}

fn read_or_empty(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

/// Free space on the volume that holds `path`.
pub(crate) fn free_bytes(path: &Path) -> Option<u64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut free = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    // SAFETY: three out-pointers to initialized u64s.
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut total_free)
    };
    (ok != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_are_recognised() {
        assert!(is_newer("0.2.9", "0.2.8"));
        assert!(is_newer("0.3.0", "0.2.99"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.2.8", "0.2.8"));
        assert!(!is_newer("0.2.8", "0.2.9"));
        // A release is newer than its own pre-release.
        assert!(is_newer("0.3.0", "0.3.0-beta.1"));
        assert!(!is_newer("0.3.0-beta.1", "0.3.0"));
        // Junk never offers an update.
        assert!(!is_newer("not a version", "0.2.8"));
        assert!(!is_newer("0.2.9", "also not"));
        // A leading v is tolerated.
        assert!(is_newer("v0.2.9", "0.2.8"));
    }

    #[test]
    fn manifests_are_read_and_rejected() {
        let good = r#"{"version":"0.2.9","tag":"v0.2.9","file":"SoundAppR-0.2.9-setup.exe",
            "sha256":"e2c7858e42d08322c3db7191555139a1f60f5513d103938465260ad28ed0e0c5",
            "size":107000000,"install_size":268000000}"#;
        let m = Manifest::parse(good).unwrap();
        assert_eq!(m.version, "0.2.9");
        assert_eq!(m.size, 107_000_000);
        // Round trip through the JSON form used for ready.json.
        assert_eq!(Manifest::parse(&m.to_json().dump()).unwrap(), m);

        // A file name that could escape the update folder.
        for bad in [
            r#"{"version":"1","tag":"v1","file":"../evil.exe","sha256":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
            r#"{"version":"1","tag":"v1","file":"ok.exe","sha256":"tooshort"}"#,
            r#"{"tag":"v1","file":"ok.exe","sha256":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
        ] {
            assert!(Manifest::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn urls_point_at_the_release_page_not_the_api() {
        assert_eq!(
            latest_url("herrbasan/soundApp_R"),
            "https://github.com/herrbasan/soundApp_R/releases/latest/download/latest.json"
        );
        assert_eq!(
            asset_url("herrbasan/soundApp_R", "v0.2.9", "SoundAppR-0.2.9-setup.exe"),
            "https://github.com/herrbasan/soundApp_R/releases/download/v0.2.9/SoundAppR-0.2.9-setup.exe"
        );
        assert!(!latest_url("a/b").contains("api.github.com"));
    }
}

/// What the user chose in the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    None,
    Update,
    Later,
    Cancel,
    Restart,
    NextStart,
    Retry,
    Close,
    /// Closed with Escape or a click outside the dialog.
    Dismiss,
}

const DIALOG_ID: u32 = 0x00A1_0000;

/// Body-text line box height for a font size.
fn dialog_line_h(px: f32) -> f32 {
    (px * 1.45).round()
}

/// Button width from its own label, so no button width is a magic rem multiple.
fn dialog_button_w(ui: &mut Ui<'_>, label: &str) -> f32 {
    let t = ui.theme;
    let upper = label.to_uppercase();
    let text_w = ui
        .text_sys
        .measure(FontFace::SemiBold, ui.font_engine, &upper, t.font_xsmall());
    (text_w + t.button_pad_x() * 2.0).round().max(t.button_min_width())
}

/// Greedy word wrap to `max_w`, measured with the text engine so a long
/// message is never clipped behind the buttons.
fn dialog_wrap(ui: &mut Ui<'_>, s: &str, px: f32, max_w: f32) -> Vec<String> {
    let mut out = Vec::new();
    for para in s.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let cand = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty()
                && ui
                    .text_sys
                    .measure(FontFace::Regular, ui.font_engine, &cand, px)
                    > max_w
            {
                out.push(std::mem::take(&mut line));
                line = word.to_string();
            } else {
                line = cand;
            }
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    out
}

/// Draw the update dialog and return what the user chose.
///
/// A free function so the layout can be rendered on its own (see the
/// `update_dialog` example) and reviewed without an installed build.
pub fn draw_update_dialog(ui: &mut Ui<'_>, win: Rect, state: &State, installed: &str) -> Choice {
    let Some(title) = dialog_title(state) else {
        return Choice::None;
    };
    let t = ui.theme;
    let mut open = true;
    let mut choice = Choice::None;

    // Fit the window: the player can be in its compact size.
    let dialog_w = (t.rem * 18.0)
        .round()
        .min((win.w - t.space_double()).max(t.rem * 12.0));
    // `Ui::dialog` puts a 3rem title bar above the body, so the body height is
    // derived from the content and the dialog never buries its buttons.
    let bar_h = (t.rem * 3.0).round();
    let pad = t.space();
    let text_w = (dialog_w - 2.0 - pad * 2.0).max(0.0);
    let heading = if dialog_w < t.rem * 16.0 { t.font_base() } else { t.font_medium() };
    let heading_lh = dialog_line_h(heading);
    let px = t.font_small();
    let lh = dialog_line_h(px);
    let progress = matches!(state, State::Downloading { .. });
    let progress_h = if progress {
        (t.rem * 0.5).round() + t.space_half()
    } else {
        0.0
    };
    let detail_lines = dialog_wrap(ui, &dialog_text(state, installed).1, px, text_w)
        .len()
        .max(1) as f32;
    let body_h = pad + heading_lh + t.space_half() + detail_lines * lh + progress_h + t.space() + t.button_height() + pad;
    let dialog_h = (bar_h + 2.0 + body_h)
        .round()
        .min((win.h - t.space()).max(bar_h + 2.0 + pad * 2.0 + t.button_height()));

    ui.dialog(DIALOG_ID, win, &mut open, &title, "", dialog_w, dialog_h, |ui, body| {
        let t = ui.theme;
        let pad = t.space();
        let x = body.x + pad;
        let right = body.x + body.w - pad;
        let width = (right - x).max(0.0);

        // The button row is anchored first; everything else stops above it.
        let h = t.button_height();
        let by = body.y + body.h - pad - h;
        let bar_h = (t.rem * 0.5).round();
        let reserve = if matches!(state, State::Downloading { .. }) {
            bar_h + t.space_half()
        } else {
            0.0
        };
        let text_bottom = by - t.space() - reserve;

        let (line, detail) = dialog_text(state, installed);
        // A small window gets a smaller heading rather than a clipped one.
        let heading = if body.w < t.rem * 16.0 { t.font_base() } else { t.font_medium() };
        let heading_lh = dialog_line_h(heading);
        let px = t.font_small();
        let lh = dialog_line_h(px);

        let mut y = body.y + pad;
        if y + heading_lh <= text_bottom {
            ui.text_clipped(
                FontFace::SemiBold,
                ui.font_engine,
                &line,
                x,
                y + heading * 0.98,
                heading,
                width,
                t.text,
            );
            y += heading_lh + t.space_half();
        }
        let room = ((text_bottom - y) / lh).floor().max(0.0) as usize;
        for part in dialog_wrap(ui, &detail, px, width).iter().take(room) {
            ui.text_clipped(
                FontFace::Regular,
                ui.font_engine,
                part,
                x,
                y + px * 0.98,
                px,
                width,
                t.text_dim,
            );
            y += lh;
        }

        if let State::Downloading { manifest, done } = state {
            let fraction = if manifest.size == 0 {
                0.0
            } else {
                (*done as f32 / manifest.size as f32).clamp(0.0, 1.0)
            };
            let bar_y = by - t.space() - bar_h;
            ui.scene.rounded_rect(x, bar_y, width, bar_h, bar_h * 0.5, t.shade3, (0, 0, 0, 0), 0.0);
            if fraction > 0.0 {
                ui.scene.rounded_rect(
                    x,
                    bar_y,
                    (width * fraction).max(bar_h),
                    bar_h,
                    bar_h * 0.5,
                    t.highlight,
                    (0, 0, 0, 0),
                    0.0,
                );
            }
        }

        // Buttons, right to left along the bottom.
        let mut x_at = right;
        let put = |ui: &mut Ui<'_>, label: &str, primary: bool, action: Choice, choice: &mut Choice, x_at: &mut f32| {
            let w = dialog_button_w(ui, label).min((width - t.button_gap()) * 0.5);
            let rect = Rect::new(*x_at - w, by, w, h);
            if ui.button(DIALOG_ID + 1 + action as u32, rect, label, "", if primary { ButtonVariant::Primary } else { ButtonVariant::Outline }) {
                *choice = action;
            }
            *x_at -= w + t.button_gap();
        };
        match state {
            // `put` walks right to left, so the primary is placed first and
            // ends up rightmost — the same order the setup pages use.
            State::Available(_) => {
                put(ui, "Update", true, Choice::Update, &mut choice, &mut x_at);
                put(ui, "Later", false, Choice::Later, &mut choice, &mut x_at);
            }
            State::Downloading { .. } => put(ui, "Cancel", false, Choice::Cancel, &mut choice, &mut x_at),
            State::Ready(_) => {
                put(ui, "Restart", true, Choice::Restart, &mut choice, &mut x_at);
                put(ui, "Next start", false, Choice::NextStart, &mut choice, &mut x_at);
            }
            State::Failed { manual, .. } => {
                if *manual {
                    put(ui, "Try again", true, Choice::Retry, &mut choice, &mut x_at);
                    put(ui, "Close", false, Choice::Close, &mut choice, &mut x_at);
                }
            }
            State::UpToDate => put(ui, "Close", true, Choice::Close, &mut choice, &mut x_at),
            _ => put(ui, "Close", true, Choice::Close, &mut choice, &mut x_at),
        }
    });
    if !open {
        return Choice::Dismiss;
    }
    choice
}

impl Controller {
    /// Draw the update dialog over the app's own UI. Call it after the app has
    /// drawn, with the same `Ui` borrow, so the dialog matches the theme.
    pub fn draw_dialog(&mut self, ui: &mut Ui<'_>, win: Rect) {
        if !self.dialog {
            return;
        }
        let state = self.state.clone();
        let installed = self.installed_version.clone();
        match draw_update_dialog(ui, win, &state, &installed) {
            Choice::None => {}
            Choice::Dismiss => {
                self.dialog = false;
                if let State::Downloading { manifest, .. } = self.state.clone() {
                    // The verified file may still arrive; the next check reuses
                    // it by checksum.
                    self.state = State::Available(manifest);
                }
            }
            Choice::Update => {
                if let Some(manifest) = self.state.manifest().cloned() {
                    self.download(manifest);
                }
            }
            Choice::Later | Choice::Cancel | Choice::Close => {
                self.dialog = false;
                if let State::Downloading { manifest, .. } = self.state.clone() {
                    self.state = State::Available(manifest);
                }
            }
            Choice::Restart => {
                self.apply_now();
            }
            Choice::NextStart => self.apply_next_start(),
            Choice::Retry => {
                if matches!(self.state, State::Failed { .. }) {
                    self.check(true);
                }
            }
        }
    }
}

fn dialog_title(state: &State) -> Option<String> {
    match state {
        State::Available(_) => Some("Update available".to_string()),
        State::Downloading { .. } => Some("Downloading".to_string()),
        State::Ready(_) => Some("Update ready".to_string()),
        State::Failed { .. } => Some("Update failed".to_string()),
        State::UpToDate => Some("No update".to_string()),
        _ => None,
    }
}

fn dialog_text(state: &State, installed: &str) -> (String, String) {
    match state {
        State::Available(m) => (
            format!("Version {} is available", m.version),
            format!("You have {installed} · {:.0} MB to download", m.size as f64 / (1024.0 * 1024.0)),
        ),
        State::Downloading { manifest, done } => (
            format!("Downloading {}", manifest.version),
            format!("{:.0} of {:.0} MB", *done as f64 / (1024.0 * 1024.0), manifest.size as f64 / (1024.0 * 1024.0)),
        ),
        State::Ready(m) => (
            format!("Version {} is ready", m.version),
            format!("Restart to switch from {installed}. Your files stay open."),
        ),
        State::Failed { message, .. } => ("The update did not work".to_string(), message.clone()),
        State::UpToDate => (
            format!("Version {installed} is the newest"),
            "There is nothing to download.".to_string(),
        ),
        _ => (String::new(), String::new()),
    }
}
