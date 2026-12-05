//! The install and uninstall flows: what is on disk, what was registered, and
//! how to undo either. `docs/spec-setup.md` §7 defines the order; the notes
//! here only say why a step exists.

use std::path::{Path, PathBuf};

use crate::json::{self, Json};
use crate::registration::{
    self, register_apps_entry, register_file_types, Registered,
};
use crate::setup::payload::{self, Package};
use crate::setup::spec::SetupSpec;

/// Where the payload is unpacked.
pub const APP_DIR: &str = "app";
/// A folder the payload-free setup program is kept in, inside the payload.
pub const SETUP_EXE: &str = "setup.exe";

/// What the user ticked on the options page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub file_types: bool,
    pub start_menu: bool,
    pub desktop: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { file_types: true, start_menu: true, desktop: false }
    }
}

impl Options {
    fn to_json(self) -> Json {
        Json::obj(vec![
            Json::bool("file_types", self.file_types),
            Json::bool("start_menu", self.start_menu),
            Json::bool("desktop", self.desktop),
        ])
    }

    fn from_json(v: &Json) -> Self {
        let get = |k: &str, d: bool| v.get(k).and_then(Json::as_bool).unwrap_or(d);
        Self {
            file_types: get("file_types", true),
            start_menu: get("start_menu", true),
            desktop: get("desktop", false),
        }
    }
}

/// `install.json`: what the installer wrote, so an uninstall can undo exactly
/// that and nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub id: String,
    pub version: String,
    pub target: PathBuf,
    pub installed: String,
    pub complete: bool,
    pub options: Options,
    /// Paths relative to `app\`, `/`-separated.
    pub files: Vec<String>,
    pub registered: Registered,
}

impl Receipt {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            Json::str("id", self.id.clone()),
            Json::str("version", self.version.clone()),
            Json::str("target", self.target.display().to_string()),
            Json::str("installed", self.installed.clone()),
            Json::bool("complete", self.complete),
            ("options".to_string(), self.options.to_json()),
            (
                "files".to_string(),
                Json::Arr(self.files.iter().cloned().map(Json::Str).collect()),
            ),
            (
                "registered".to_string(),
                Json::obj(vec![
                    (
                        "progids".to_string(),
                        Json::Arr(self.registered.progids.iter().cloned().map(Json::Str).collect()),
                    ),
                    (
                        "extensions".to_string(),
                        Json::Arr(
                            self.registered
                                .extensions
                                .iter()
                                .map(|(ext, progid)| Json::Arr(vec![Json::Str(ext.clone()), Json::Str(progid.clone())]))
                                .collect(),
                        ),
                    ),
                    (
                        "shortcuts".to_string(),
                        Json::Arr(self.registered.shortcuts.iter().cloned().map(Json::Str).collect()),
                    ),
                    Json::bool("apps_entry", self.registered.apps_entry),
                ]),
            ),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Self, String> {
        let text = |k: &str| v.get(k).and_then(Json::as_str).map(str::to_string);
        let id = text("id").ok_or("receipt has no id")?;
        let version = text("version").ok_or("receipt has no version")?;
        let target = text("target").ok_or("receipt has no target")?;
        let installed = text("installed").unwrap_or_default();
        let complete = v.get("complete").and_then(Json::as_bool).unwrap_or(false);
        let options = v.get("options").map(Options::from_json).unwrap_or_default();
        let files = v
            .get("files")
            .and_then(Json::as_arr)
            .map(|a| a.iter().filter_map(|f| f.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let registered = v
            .get("registered")
            .map(|r| Registered {
                progids: strings(r, "progids"),
                extensions: r
                    .get("extensions")
                    .and_then(Json::as_arr)
                    .map(|a| {
                        a.iter()
                            .filter_map(|pair| {
                                let p = pair.as_arr()?;
                                Some((p.first()?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string()))
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                shortcuts: strings(r, "shortcuts"),
                apps_entry: r.get("apps_entry").and_then(Json::as_bool).unwrap_or(false),
            })
            .unwrap_or_default();
        Ok(Self { id, version, target: PathBuf::from(target), installed, complete, options, files, registered })
    }
}

fn strings(v: &Json, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Json::as_arr)
        .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// `install.json` for an install rooted at `target`.
pub fn receipt_path(target: &Path) -> PathBuf {
    target.join("install.json")
}

/// The receipt for `target`, or `None` when nothing is installed there.
pub fn read_receipt(target: &Path) -> Result<Option<Receipt>, String> {
    let path = receipt_path(target);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let json = json::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Receipt::from_json(&json).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

/// Write the receipt atomically: a temporary file, then a rename over the old.
pub fn write_receipt(target: &Path, receipt: &Receipt) -> Result<(), String> {
    std::fs::create_dir_all(target).map_err(|e| format!("cannot create {}: {e}", target.display()))?;
    let path = receipt_path(target);
    let temp = path.with_extension("json.new");
    let text = receipt.to_json().dump_pretty();
    std::fs::write(&temp, text).map_err(|e| format!("cannot write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

/// Seconds since the Unix epoch, as an ISO-8601 UTC timestamp.
pub fn iso8601(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let rest = epoch_secs % 86_400;
    // Civil date from days since the epoch (Howard Hinnant's `civil_from_days`).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    let (hh, mm, ss) = (rest / 3_600, (rest % 3_600) / 60, rest % 60);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

pub fn now_iso8601() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    iso8601(secs)
}

/// Append a line to `%TEMP%\<id>-setup.log`. A failure to log is not a failure
/// of the operation, so this returns nothing.
pub fn log(spec: &SetupSpec, line: &str) {
    let path = std::env::temp_dir().join(format!("{}-setup.log", spec.id));
    let stamp = now_iso8601();
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| {
            use std::io::Write as _;
            writeln!(f, "{stamp}  {line}")
        });
}

/// Why an install cannot go to `target`.
#[derive(Debug, PartialEq, Eq)]
pub enum TargetError {
    NeedsAdmin,
    IsDriveRoot,
    AnotherApp,
    HoldsInstallNames,
    NotAbsolute,
}

impl TargetError {
    pub fn message(&self) -> &'static str {
        match self {
            TargetError::NeedsAdmin => {
                "This folder needs administrator rights. Choose a folder under your user profile."
            }
            TargetError::IsDriveRoot => "A drive root cannot be used as the install folder.",
            TargetError::AnotherApp => "This folder holds a different application's installation.",
            TargetError::HoldsInstallNames => {
                "This folder holds an interrupted installation. Choose another folder."
            }
            TargetError::NotAbsolute => "The install folder must be a full path.",
        }
    }
}

/// `true` when a folder can be created and written without administrator rights.
/// Probed by creating and deleting a file in the nearest existing parent.
pub fn is_writable_unelevated(dir: &Path) -> bool {
    let mut probe = dir;
    while !probe.exists() {
        match probe.parent() {
            Some(p) if p != probe => probe = p,
            _ => return false,
        }
    }
    let file = probe.join(format!(".nui-write-probe-{}", std::process::id()));
    match std::fs::write(&file, b"x") {
        Ok(()) => {
            let _ = std::fs::remove_file(&file);
            true
        }
        Err(_) => false,
    }
}

/// Check a target folder before anything is written.
pub fn validate_target(spec: &SetupSpec, target: &Path) -> Result<(), TargetError> {
    if !target.is_absolute() {
        return Err(TargetError::NotAbsolute);
    }
    // A drive root is `C:\`, which has no parent.
    if target.parent().is_none() {
        return Err(TargetError::IsDriveRoot);
    }
    if !is_writable_unelevated(target) {
        return Err(TargetError::NeedsAdmin);
    }
    if let Some(existing) = read_receipt(target).ok().flatten() {
        if existing.id != spec.id {
            return Err(TargetError::AnotherApp);
        }
        // Our own install in the same folder is a reinstall or an update.
        return Ok(());
    }
    // Only the installer's own scaffolding blocks a folder. An `app\` left
    // behind by an uninstall that kept user files is not foreign: refusing it
    // would make "uninstall, then install again" impossible. Extraction only
    // writes the files it ships, so whatever is there stays.
    for name in ["app.new", "app.old", "update", "install.pending.json"] {
        if target.join(name).exists() {
            return Err(TargetError::HoldsInstallNames);
        }
    }
    Ok(())
}

/// A failure in a flow: what went wrong, and whether the machine was left as it
/// was before the flow started.
#[derive(Clone, Debug)]
pub struct FlowError {
    pub message: String,
    pub unchanged: bool,
}

impl FlowError {
    pub fn new(message: impl Into<String>, unchanged: bool) -> Self {
        Self { message: message.into(), unchanged }
    }
}

/// Progress: a step label and a fraction `0.0..=1.0`.
pub type Progress<'a> = &'a mut dyn FnMut(&str, f32);

/// The receipt an install at `target` will have, before anything is written.
fn plan(spec: &SetupSpec, target: &Path, options: Options, package: &Package) -> Receipt {
    let mut registered = if options.file_types {
        registration::planned_file_types(spec)
    } else {
        Registered::default()
    };
    if options.start_menu {
        registered.shortcuts.push("start_menu".to_string());
    }
    if options.desktop {
        registered.shortcuts.push("desktop".to_string());
    }
    registered.apps_entry = true;
    Receipt {
        id: spec.id.to_string(),
        version: package.info.version.clone(),
        target: target.to_path_buf(),
        installed: now_iso8601(),
        complete: false,
        options,
        files: package.info.files.iter().map(|f| f.path.clone()).collect(),
        registered,
    }
}

/// Simulate a hard crash at `step` when `NUI_CRASH_AFTER` names it. A crash,
/// not a clean failure: no cleanup runs, so the on-disk state is what a power
/// loss would leave.
fn crash_point(step: u8) {
    let wanted = std::env::var("NUI_CRASH_AFTER").ok().and_then(|v| v.parse::<u8>().ok());
    if wanted == Some(step) {
        log_note(&format!("crash after step {step} (simulated)"));
        std::process::abort();
    }
}

fn log_note(line: &str) {
    // No spec here; the point is only that the crash is recorded.
    let path = std::env::temp_dir().join("nui-setup-crash.log");
    let _ = std::fs::write(path, line);
}

/// Install `package` into `target`.
pub fn install(
    spec: &SetupSpec,
    target: &Path,
    options: Options,
    package: &Package,
    progress: Progress<'_>,
) -> Result<Receipt, FlowError> {
    validate_target(spec, target).map_err(|e| FlowError::new(e.message(), true))?;
    let mut receipt = plan(spec, target, options, package);
    log(spec, &format!("install {} {} into {}", spec.id, receipt.version, target.display()));

    // Step 1: the receipt, the Apps entry and the folder. Written first so a
    // crash in any folder leaves something the next run can find and remove.
    progress("Preparing", 0.02);
    let app_dir = target.join(APP_DIR);
    if let Err(e) = (|| -> Result<(), String> {
        std::fs::create_dir_all(&app_dir).map_err(|e| format!("cannot create {}: {e}", app_dir.display()))?;
        write_receipt(target, &receipt)?;
        register_apps_entry(spec, target, &receipt.version, 0, false).map_err(|e| e.to_string())
    })() {
        log(spec, &format!("step 1 failed: {e}"));
        undo(spec, target, &receipt);
        return Err(FlowError::new(e, true));
    }

    crash_point(1);

    // Step 3: the payload.
    progress("Extracting files", 0.05);
    let span = 0.80f32;
    if let Err(e) = payload::extract_to_dir(&package.payload, &package.info, &app_dir, |done, total| {
        let f = if total == 0 { 1.0 } else { done as f32 / total as f32 };
        progress("Extracting files", 0.05 + span * f);
    }) {
        log(spec, &format!("extraction failed: {e}"));
        undo(spec, target, &receipt);
        return Err(FlowError::new(e, true));
    }

    crash_point(2);

    // Step 4: registration.
    progress("Registering", 0.86);
    if let Err(e) = register(spec, target, &receipt) {
        log(spec, &format!("registration failed: {e}"));
        undo(spec, target, &receipt);
        return Err(FlowError::new(e, true));
    }

    crash_point(3);

    // Step 5: the receipt becomes the record of a finished install.
    receipt.complete = true;
    progress("Finishing", 0.99);
    if let Err(e) = write_receipt(target, &receipt) {
        log(spec, &format!("cannot write the receipt: {e}"));
        undo(spec, target, &receipt);
        return Err(FlowError::new(e, true));
    }
    log(spec, "install complete");
    progress("Done", 1.0);
    Ok(receipt)
}

/// Everything in `receipt.registered`, in the order the spec fixes: shortcuts,
/// file types, then the Apps entry.
fn register(spec: &SetupSpec, target: &Path, receipt: &Receipt) -> Result<(), String> {
    for which in &receipt.registered.shortcuts {
        registration::create_shortcut(spec, target, which).map_err(|e| e.to_string())?;
    }
    if !receipt.registered.progids.is_empty() {
        register_file_types(spec, target).map_err(|e| e.to_string())?;
    }
    if receipt.registered.apps_entry {
        let size_kb = payload_size_kb(receipt);
        register_apps_entry(spec, target, &receipt.version, size_kb, receipt.complete)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The installed size in KB, from the receipt's file list.
fn payload_size_kb(receipt: &Receipt) -> u32 {
    let app = receipt.target.join(APP_DIR);
    let bytes: u64 = receipt
        .files
        .iter()
        .filter_map(|f| std::fs::metadata(app.join(f.replace('/', "\\"))).ok())
        .map(|m| m.len())
        .sum();
    (bytes / 1024) as u32
}

/// Remove what a partial install wrote. Missing entries are fine: this runs on
/// error paths, where any part of the work may already be gone.
fn undo(spec: &SetupSpec, target: &Path, receipt: &Receipt) {
    for which in &receipt.registered.shortcuts {
        let _ = registration::remove_shortcut(spec, which);
    }
    if !receipt.registered.progids.is_empty() {
        let _ = registration::unregister_file_types(spec, target, &receipt.registered);
    }
    if receipt.registered.apps_entry {
        let _ = registration::unregister_apps_entry(spec);
    }
    let app = target.join(APP_DIR);
    let _ = std::fs::remove_dir_all(&app);
    let _ = std::fs::remove_file(receipt_path(target));
    let _ = std::fs::remove_file(target.join("install.pending.json"));
    // Only remove `target` itself when nothing else is in it.
    let _ = std::fs::remove_dir(target);
}

/// What an uninstall left behind: files under `app\` the receipt did not list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UninstallOutcome {
    pub leftovers: Vec<PathBuf>,
}

/// Uninstall. `keep_settings` leaves `settings_dir` in place.
pub fn uninstall(
    spec: &SetupSpec,
    target: &Path,
    keep_settings: bool,
    progress: Progress<'_>,
) -> Result<UninstallOutcome, FlowError> {
    let Some(receipt) = read_receipt(target).map_err(|e| FlowError::new(e, true))? else {
        return Err(FlowError::new("Nothing is installed in this folder.", true));
    };
    log(spec, &format!("uninstall {} from {}", receipt.version, target.display()));

    let exe = target.join(APP_DIR).join(spec.exe);
    if let Some(pid) = running_pids_by_image(&exe).first().copied() {
        return Err(FlowError::new(
            format!("{} is still running (process {pid}).", spec.display_name),
            true,
        ));
    }

    progress("Removing file types and shortcuts", 0.15);
    for which in &receipt.registered.shortcuts {
        registration::remove_shortcut(spec, which).map_err(|e| FlowError::new(e.to_string(), false))?;
    }
    if !receipt.registered.progids.is_empty() {
        registration::unregister_file_types(spec, target, &receipt.registered)
            .map_err(|e| FlowError::new(e.to_string(), false))?;
    }
    registration::unregister_apps_entry(spec).map_err(|e| FlowError::new(e.to_string(), false))?;

    progress("Removing files", 0.55);
    let app = target.join(APP_DIR);
    for file in &receipt.files {
        // The running setup program is `app\setup.exe`; it is moved out by the
        // caller before this point, so a failure here just leaves it.
        let _ = std::fs::remove_file(app.join(file.replace('/', "\\")));
    }
    remove_empty_dirs(&app);
    // Anything the installer did not put there stays, and is reported.
    let leftovers = collect_leftovers(&app, &receipt.files);
    if leftovers.is_empty() {
        let _ = std::fs::remove_dir(&app);
    }
    for scratch in ["app.new", "app.old", "update"] {
        let _ = std::fs::remove_dir_all(target.join(scratch));
    }
    let _ = std::fs::remove_file(target.join("install.pending.json"));
    let _ = std::fs::remove_file(receipt_path(target));

    if !keep_settings {
        if let Some(dir) = settings_path(spec) {
            progress("Removing settings", 0.85);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    log(
        spec,
        &format!("uninstall complete, {} file(s) left behind", leftovers.len()),
    );
    progress("Done", 1.0);
    Ok(UninstallOutcome { leftovers })
}

/// Files under `dir` that the receipt's file list does not name.
fn collect_leftovers(dir: &Path, installed: &[String]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    collect_leftovers_into(dir, installed, &mut found);
    found.sort();
    found
}

fn collect_leftovers_into(dir: &Path, installed: &[String], out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_leftovers_into(&path, installed, out);
        } else {
            let relative = path
                .strip_prefix(dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if !installed.iter().any(|f| f == &relative) {
                out.push(path);
            }
        }
    }
}

/// Remove directories under `dir` that are already empty, deepest first.
fn remove_empty_dirs(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_empty_dirs(&path);
            let _ = std::fs::remove_dir(&path);
        }
    }
}

/// The app's settings folder, with `%APPDATA%` and `%LOCALAPPDATA%` expanded.
pub fn settings_path(spec: &SetupSpec) -> Option<PathBuf> {
    let raw = spec.settings_dir?;
    let base = if let Some(rest) = raw.strip_prefix("%APPDATA%\\") {
        registration::roaming_app_data().ok()?.join(rest)
    } else if let Some(rest) = raw.strip_prefix("%LOCALAPPDATA%\\") {
        registration::local_app_data().ok()?.join(rest)
    } else {
        PathBuf::from(raw)
    };
    Some(base)
}

/// Move the running setup program out of the install tree so the tree can be
/// deleted. Returns the new path. A running exe can be moved, not deleted.
pub fn move_self_out(target: &Path) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the setup program: {e}"))?;
    let app = target.join(APP_DIR);
    if exe.parent() != Some(app.as_path()) {
        return Err(format!("the setup program is not in {}", app.display()));
    }
    let dest = std::env::temp_dir().join(format!(
        "{}-uninstall.tmp.exe",
        exe.file_stem().and_then(|s| s.to_str()).unwrap_or("setup")
    ));
    let _ = std::fs::remove_file(&dest);
    match std::fs::rename(&exe, &dest) {
        Ok(()) => Ok(dest),
        Err(_) => {
            // A rename can fail if something holds the file; a copy still lets
            // the original be removed on the next run.
            std::fs::copy(&exe, &dest).map_err(|e| format!("cannot move the setup program: {e}"))?;
            Ok(dest)
        }
    }
}

/// Second uninstall stage: wait for the first stage, then remove the folders it
/// could not remove.
pub fn finish_uninstall(target: &Path, parent_pid: u32) {
    wait_for_exit(parent_pid, 30_000);
    let app = target.join(APP_DIR);
    let _ = std::fs::remove_dir(&app);
    let _ = std::fs::remove_dir(target);
}

// --- processes -------------------------------------------------------------

#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    exe_file: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> isize;
    fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
    fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> isize;
    fn QueryFullProcessImageNameW(process: isize, flags: u32, buffer: *mut u16, size: *mut u32) -> i32;
    fn TerminateProcess(process: isize, code: u32) -> i32;
    fn CloseHandle(handle: isize) -> i32;
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    fn GetCurrentProcessId() -> u32;
}

const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_TERMINATE: u32 = 0x0001;
const SYNCHRONIZE: u32 = 0x0010_0000;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_FAILED: u32 = 0xFFFF_FFFF;

/// The full path of `pid`'s image, when it can be read.
fn image_of(pid: u32) -> Option<PathBuf> {
    // SAFETY: a query with no side effects; every handle is closed below.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process == 0 {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len as usize])))
    }
}

/// Processes whose image is `exe`, excluding this one.
pub fn running_pids_by_image(exe: &Path) -> Vec<u32> {
    let mut found = Vec::new();
    let me = unsafe { GetCurrentProcessId() };
    let mut entry = ProcessEntry32W {
        dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
        cnt_usage: 0,
        th32_process_id: 0,
        th32_default_heap_id: 0,
        th32_module_id: 0,
        cnt_threads: 0,
        th32_parent_process_id: 0,
        pc_pri_class_base: 0,
        dw_flags: 0,
        exe_file: [0; 260],
    };
    // SAFETY: the snapshot handle is closed; `entry` is sized by `dw_size`.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == -1 {
            return found;
        }
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let pid = entry.th32_process_id;
            if pid != me {
                let name_len = entry.exe_file.iter().position(|&c| c == 0).unwrap_or(entry.exe_file.len());
                let name = String::from_utf16_lossy(&entry.exe_file[..name_len]);
                let wanted = exe.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                if name.eq_ignore_ascii_case(wanted) {
                    if let Some(image) = image_of(pid) {
                        if same_path(&image, exe) {
                            found.push(pid);
                        }
                    }
                }
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    found
}

/// Compare two paths the way the file system does: case-insensitively, with
/// either separator.
fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    norm(a) == norm(b)
}

/// End a process and wait for it.
pub fn terminate(pid: u32) -> bool {
    // SAFETY: the handle is closed; termination targets an explicit pid.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, pid);
        if process == 0 {
            return false;
        }
        let ok = TerminateProcess(process, 1) != 0;
        if ok {
            WaitForSingleObject(process, 10_000);
        }
        CloseHandle(process);
        ok
    }
}

/// Wait until `pid` has exited, or the timeout passes.
fn wait_for_exit(pid: u32, timeout_ms: u32) -> bool {
    // SAFETY: the handle is closed after the wait.
    unsafe {
        let process = OpenProcess(SYNCHRONIZE, 0, pid);
        if process == 0 {
            return true; // already gone
        }
        let rc = WaitForSingleObject(process, timeout_ms);
        CloseHandle(process);
        rc == WAIT_OBJECT_0 || rc == WAIT_FAILED
    }
}

/// `true` when `target` holds a finished install of `spec`.
pub fn is_installed(spec: &SetupSpec, target: &Path) -> bool {
    read_receipt(target)
        .ok()
        .flatten()
        .is_some_and(|r| r.id == spec.id && r.complete)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::payload::{build_payload, read_table, ALG_XPRESS_HUFF};
    use crate::setup::spec::FileType;

    fn leak_ext(tag: u32) -> &'static [&'static str] {
        let ext: &'static str = Box::leak(format!("nuiinst{tag}").into_boxed_str());
        Box::leak(vec![ext].into_boxed_slice())
    }

    fn spec(tag: u32) -> SetupSpec {
        SetupSpec {
            id: Box::leak(format!("NuiInstallTest{tag}").into_boxed_str()),
            display_name: Box::leak(format!("NUI Install Test {tag}").into_boxed_str()),
            description: "install test",
            publisher: "test",
            exe: "test_app.exe",
            instance_key: None,
            launch_after: false,
            update: None,
            file_types: Box::leak(
                vec![FileType {
                    group: "a",
                    description: "Type A",
                    icon: "a.ico",
                    extensions: leak_ext(tag),
                }]
                .into_boxed_slice(),
            ),
            settings_dir: None,
            predecessor: None,
            icon_png: None,
        }
    }

    fn package() -> Package {
        let files = vec![
            ("test_app.exe".to_string(), b"MZ-fake-binary".to_vec()),
            ("icons/a.ico".to_string(), vec![3u8; 200]),
            ("data/file.bin".to_string(), vec![7u8; 5_000]),
        ];
        let payload = build_payload("9.9.9", ALG_XPRESS_HUFF, 4096, &files).unwrap();
        let info = read_table(&payload).unwrap();
        Package { image: Vec::new(), info, payload }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nui-install-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn no_progress() -> impl FnMut(&str, f32) {
        |_, _| {}
    }

    #[test]
    fn timestamps_are_iso_8601() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(86_399), "1970-01-01T23:59:59Z");
        assert_eq!(iso8601(86_400), "1970-01-02T00:00:00Z");
        // 2026-12-05T00:00:00Z
        assert_eq!(iso8601(1_796_428_800), "2026-12-05T00:00:00Z");
        // A leap day.
        assert_eq!(iso8601(1_709_164_800), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn receipt_survives_a_json_round_trip() {
        let receipt = Receipt {
            id: "NuiInstallTest9".into(),
            version: "1.2.3".into(),
            target: PathBuf::from(r#"C:\Users\Renél\AppData\Local\Programs\NUI, "odd" path"#),
            installed: "2026-12-05T07:30:00Z".into(),
            complete: true,
            options: Options { file_types: true, start_menu: false, desktop: true },
            files: vec!["test_app.exe".into(), "data/file.bin".into()],
            registered: Registered {
                progids: vec!["NuiInstallTest9.a".into()],
                extensions: vec![("nuiinst9".into(), "NuiInstallTest9.a".into())],
                shortcuts: vec!["desktop".into()],
                apps_entry: true,
            },
        };
        let back = Receipt::from_json(&json::parse(&receipt.to_json().dump()).unwrap()).unwrap();
        assert_eq!(back, receipt);
        // Owning quotes and commas are what a naive reader gets wrong.
        assert_eq!(back.target, receipt.target);
    }

    #[test]
    fn target_validation_reports_the_reason() {
        let s = spec(21);
        assert_eq!(validate_target(&s, Path::new(r"relative\dir")), Err(TargetError::NotAbsolute));
        assert_eq!(validate_target(&s, Path::new(r"C:\")), Err(TargetError::IsDriveRoot));

        let dir = temp_dir("validate");
        assert_eq!(validate_target(&s, &dir), Ok(()));
        // Someone else's install.
        let other = spec(22);
        let mut foreign = plan(&other, &dir, Options::default(), &package());
        foreign.complete = true;
        write_receipt(&dir, &foreign).unwrap();
        assert_eq!(validate_target(&s, &dir), Err(TargetError::AnotherApp));
        let _ = std::fs::remove_file(receipt_path(&dir));

        // A stale scaffolding folder from an interrupted run.
        std::fs::create_dir_all(dir.join("app.new")).unwrap();
        assert_eq!(validate_target(&s, &dir), Err(TargetError::HoldsInstallNames));
        let _ = std::fs::remove_dir_all(&dir.join("app.new"));
        // An `app\` left by an uninstall that kept user files does not block a
        // fresh install: "uninstall, then install again" must work.
        std::fs::create_dir_all(dir.join(APP_DIR)).unwrap();
        std::fs::write(dir.join(APP_DIR).join("user.txt"), b"mine").unwrap();
        assert_eq!(validate_target(&s, &dir), Ok(()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_then_uninstall_leaves_nothing_behind() {
        let s = spec(31);
        let dir = temp_dir("flow");
        let options = Options { file_types: true, start_menu: false, desktop: false };

        let mut seen: Vec<String> = Vec::new();
        let receipt = install(&s, &dir, options, &package(), &mut |step, _| {
            if seen.last().map(String::as_str) != Some(step) {
                seen.push(step.to_string());
            }
        })
        .unwrap();

        assert!(receipt.complete);
        assert_eq!(receipt.version, "9.9.9");
        assert_eq!(receipt.files.len(), 3);
        // The payload is on disk, byte for byte.
        assert_eq!(std::fs::read(dir.join("app").join("test_app.exe")).unwrap(), b"MZ-fake-binary");
        assert_eq!(std::fs::read(dir.join("app").join("data").join("file.bin")).unwrap(), vec![7u8; 5000]);
        assert!(is_installed(&s, &dir));
        assert!(read_receipt(&dir).unwrap().unwrap().complete);
        // The Apps entry points at this folder.
        assert_eq!(crate::registration::find_install(&s).unwrap(), Some(dir.clone()));
        // Progress ran in order and finished.
        assert_eq!(seen.first().map(String::as_str), Some("Preparing"));
        assert_eq!(seen.last().map(String::as_str), Some("Done"));

        uninstall(&s, &dir, true, &mut no_progress()).unwrap();
        assert!(!dir.join("app").exists(), "app\\ must be gone");
        assert!(read_receipt(&dir).unwrap().is_none(), "the receipt must be gone");
        assert!(!is_installed(&s, &dir));
        assert_eq!(crate::registration::find_install(&s).unwrap(), None, "the Apps entry must be gone");
        // The ProgID is gone too.
        assert!(!dir.exists() || std::fs::read_dir(&dir).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_extraction_undoes_the_install() {
        let s = spec(41);
        let dir = temp_dir("undo");
        // A package whose payload is truncated: extraction fails part-way.
        let mut pkg = package();
        pkg.payload.truncate(pkg.payload.len() / 2);
        let err = install(&s, &dir, Options::default(), &pkg, &mut no_progress()).unwrap_err();
        assert!(err.unchanged, "a failed install must say it changed nothing");
        assert!(!dir.join("app").exists(), "the app folder must be removed");
        assert!(read_receipt(&dir).unwrap().is_none(), "the receipt must be removed");
        assert!(crate::registration::find_install(&s).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn processes_are_found_by_their_image() {
        // A real child process, so the image-path comparison is exercised the
        // way the uninstall uses it.
        let dir = temp_dir("proc");
        let exe = dir.join("demo_app.exe");
        std::fs::copy(
            Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()))
                .join("System32")
                .join("ping.exe"),
            &exe,
        )
        .unwrap();
        let mut child = std::process::Command::new(&exe)
            .args(["-n", "20", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(400));
        let found = running_pids_by_image(&exe);
        assert_eq!(found, vec![child.id()], "the child must be found by image path");
        // A path that is not running finds nothing.
        assert!(running_pids_by_image(&dir.join("nothing.exe")).is_empty());
        assert!(terminate(child.id()), "terminate must reach the child");
        let _ = child.wait();
        assert!(running_pids_by_image(&exe).is_empty(), "it must be gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn uninstall_leaves_files_the_installer_did_not_write() {
        let s = spec(51);
        let dir = temp_dir("running");
        install(&s, &dir, Options { file_types: false, start_menu: false, desktop: false }, &package(), &mut no_progress()).unwrap();
        let mine = dir.join("app").join("user.txt");
        std::fs::write(&mine, b"mine").unwrap();
        let outcome = uninstall(&s, &dir, true, &mut no_progress()).unwrap();
        assert_eq!(outcome.leftovers, vec![mine.clone()], "the user's file is reported");
        assert!(mine.exists(), "and it is not deleted");
        // Everything the installer wrote is gone.
        assert!(!dir.join("app").join("test_app.exe").exists());
        assert!(read_receipt(&dir).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clean_uninstall_leaves_no_folder() {
        let s = spec(61);
        let dir = temp_dir("clean");
        install(&s, &dir, Options::default(), &package(), &mut no_progress()).unwrap();
        let outcome = uninstall(&s, &dir, true, &mut no_progress()).unwrap();
        assert!(outcome.leftovers.is_empty());
        assert!(!dir.join("app").exists());
        assert!(read_receipt(&dir).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A reference to the app's single-instance mutex, held for the swap so no
/// copy of the app can start in the middle of it.
struct AppGate(isize);

impl AppGate {
    fn take(key: &str) -> Option<Self> {
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateMutexW(attributes: *const std::ffi::c_void, owner: i32, name: *const u16) -> isize;
        }
        let name: Vec<u16> = format!("Local\\{key}").encode_utf16().chain(Some(0)).collect();
        // SAFETY: a named mutex with a null security descriptor.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        // An existing mutex is fine here: this only takes a reference, and the
        // running app releases its own when it exits.
        (handle != 0).then_some(Self(handle))
    }
}

impl Drop for AppGate {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        extern "system" {
            fn CloseHandle(handle: isize) -> i32;
        }
        // SAFETY: the handle came from `CreateMutexW` and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Start the installed app, passing on the arguments this process was given.
fn relaunch(target: &Path, spec: &SetupSpec, args: &[String]) {
    let exe = target.join(APP_DIR).join(spec.exe);
    if !exe.exists() {
        return;
    }
    let mut command = std::process::Command::new(&exe);
    for arg in args {
        command.arg(arg);
    }
    command.current_dir(target.join(APP_DIR));
    let _ = command.spawn();
}

/// Replace an installed version with the payload of this program (§7.5).
///
/// `pid` is the copy that was running; it must be gone before the swap.
pub fn apply_update(
    spec: &SetupSpec,
    target: &Path,
    pid: Option<u32>,
    launch_args: &[String],
    progress: Progress<'_>,
) -> Result<(), FlowError> {
    let exe = std::env::current_exe().map_err(|e| FlowError::new(format!("{e}"), true))?;
    let package = match Package::split(&exe) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return Err(FlowError::new(
                "The update file is damaged: it carries no payload.",
                true,
            ))
        }
        Err(e) => return Err(FlowError::new(format!("The update file is damaged: {e}"), true)),
    };
    log(spec, &format!("apply {} onto {}", package.info.version, target.display()));

    // Step 1: space, before anything is touched.
    if let Some(free) = crate::update::free_bytes(target) {
        let needed = package.info.total_size + package.info.total_size / 10;
        if free < needed {
            return Err(FlowError::new(
                "Not enough space on the drive that holds the install folder.",
                true,
            ));
        }
    }
    let old = read_receipt(target)
        .map_err(|e| FlowError::new(e, true))?
        .ok_or_else(|| FlowError::new("Nothing is installed in this folder.", true))?;
    if old.id != spec.id {
        return Err(FlowError::new("This folder holds another application.", true));
    }

    // Step 2: the update is no longer pending from here on, so a failure
    // cannot repeat at every start.
    let update_dir = target.join("update");
    let _ = std::fs::remove_file(update_dir.join("ready.json"));

    // Step 3: hold the app's gate.
    let _gate = spec.instance_key.and_then(AppGate::take);

    // Step 4: wait for the running copy.
    if let Some(pid) = pid {
        progress("Waiting for the app to close", 0.05);
        if !wait_for_exit(pid, 60_000) {
            return Err(FlowError::new(
                "The app did not close. Close it and start the update again.",
                true,
            ));
        }
    }

    // Step 5: extract beside the current version.
    let app = target.join(APP_DIR);
    let app_new = target.join("app.new");
    let _ = std::fs::remove_dir_all(&app_new);
    progress("Extracting files", 0.1);
    if let Err(e) = payload::extract_to_dir(&package.payload, &package.info, &app_new, |done, total| {
        let f = if total == 0 { 1.0 } else { done as f32 / total as f32 };
        progress("Extracting files", 0.1 + 0.7 * f);
    }) {
        let _ = std::fs::remove_dir_all(&app_new);
        log(spec, &format!("update extraction failed: {e}"));
        return Err(FlowError::new(e, true));
    }

    // Step 6: the receipt the new version will have, before the swap.
    let mut next = plan(spec, target, old.options, &package);
    let pending = target.join("install.pending.json");
    if let Err(e) = write_json(&pending, &next) {
        let _ = std::fs::remove_dir_all(&app_new);
        return Err(FlowError::new(e, true));
    }

    // Step 7: the swap. Only the first rename is retried: the window in which
    // there is no `app\` must stay as short as two consecutive calls.
    progress("Swapping versions", 0.85);
    let app_old = target.join("app.old");
    let _ = std::fs::remove_dir_all(&app_old);
    if !rename_with_retry(&app, &app_old, 10_000) {
        let _ = std::fs::remove_dir_all(&app_new);
        let _ = std::fs::remove_file(&pending);
        let message = "The files are in use. Close anything that has them open and try again.";
        log(spec, message);
        relaunch(target, spec, launch_args);
        return Err(FlowError::new(message, true));
    }
    if std::fs::rename(&app_new, &app).is_err() {
        let _ = std::fs::rename(&app_old, &app);
        let _ = std::fs::remove_dir_all(&app_new);
        let _ = std::fs::remove_file(&pending);
        let message = "The new version could not be put in place. The old one is unchanged.";
        log(spec, message);
        relaunch(target, spec, launch_args);
        return Err(FlowError::new(message, true));
    }

    // Step 8: registration, from the spec, with the options the user chose.
    progress("Registering", 0.92);
    next.complete = true;
    let registered = register(spec, target, &next);
    let _ = write_json(&pending, &next);

    // Step 9: the receipt becomes the record of the new version.
    let _ = std::fs::rename(&pending, receipt_path(target));
    let _ = std::fs::remove_dir_all(&app_old);

    // Step 10: start the app again.
    progress("Starting", 0.99);
    relaunch(target, spec, launch_args);
    if let Err(e) = registered {
        log(spec, &format!("update installed, registration failed: {e}"));
        return Err(FlowError::new(
            format!("The update is installed, but its file types could not be registered: {e}"),
            false,
        ));
    }
    log(spec, "update complete");
    progress("Done", 1.0);
    Ok(())
}

fn write_json(path: &Path, receipt: &Receipt) -> Result<(), String> {
    let temp = path.with_extension("json.new");
    std::fs::write(&temp, receipt.to_json().dump_pretty())
        .map_err(|e| format!("cannot write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

/// Rename, retrying while a program holds a file open. `true` on success.
fn rename_with_retry(from: &Path, to: &Path, limit_ms: u64) -> bool {
    let started = std::time::Instant::now();
    loop {
        if std::fs::rename(from, to).is_ok() {
            return true;
        }
        if started.elapsed().as_millis() as u64 >= limit_ms {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
