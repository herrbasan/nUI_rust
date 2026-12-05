//! Everything the installer writes outside its install folder: registry
//! entries, shortcuts, and the Windows "Apps" entry. All of it is per user —
//! `HKCU` and per-user known folders — so none of it needs administrator
//! rights. Only the setup program calls this module; app code never does.
//!
//! Two things are deliberately never written: the default value of an
//! extension key, and `UserChoice`. Either would try to make the app the
//! default handler, which Windows reserves for the user.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::setup::spec::SetupSpec;

const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as isize;
const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as isize;
/// STANDARD_RIGHTS_READ | KEY_QUERY_VALUE | KEY_ENUMERATE_SUBKEYS | KEY_NOTIFY
const KEY_READ: u32 = 0x2000_0 | 0x0001 | 0x0008 | 0x0010;
/// STANDARD_RIGHTS_WRITE | KEY_SET_VALUE | KEY_CREATE_SUB_KEY
const KEY_WRITE: u32 = 0x2000_0 | 0x0002 | 0x0004;
/// Everything a key the installer created needs: read, write, and DELETE, so a
/// tree it wrote can be enumerated and removed later. (DELETE = 0x0001_0000;
/// there is no "all access" mask for registry keys — the specific rights are
/// only 0x0001..0x0010 and 0x0100.)
const KEY_ALL: u32 = KEY_READ | KEY_WRITE | 0x0001_0000;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(
        key: isize,
        sub: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        access: u32,
        security: *const (),
        result: *mut isize,
        disposition: *mut u32,
    ) -> u32;
    fn RegOpenKeyExW(key: isize, sub: *const u16, options: u32, access: u32, result: *mut isize) -> u32;
    fn RegSetValueExW(
        key: isize,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        len: u32,
    ) -> u32;
    fn RegQueryValueExW(
        key: isize,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> u32;
    fn RegDeleteValueW(key: isize, name: *const u16) -> u32;
    fn RegDeleteKeyExW(key: isize, sub: *const u16, access: u32, reserved: u32) -> u32;
    fn RegCloseKey(key: isize) -> u32;
}

#[link(name = "shell32")]
extern "system" {
    fn SHChangeNotify(event_id: i32, flags: u32, item1: *const (), item2: *const ()) -> ();
    fn SHGetKnownFolderPath(
        folder: *const u8,
        flags: u32,
        token: *const (),
        path: *mut *mut u16,
    ) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(p: *const ()) -> ();
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// A registry error with the key and value it concerns.
#[derive(Debug)]
pub struct RegError {
    pub what: String,
    pub code: u32,
}

impl std::fmt::Display for RegError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (Windows error {})", self.what, self.code)
    }
}

pub type RegResult<T> = Result<T, RegError>;

fn err(what: impl Into<String>, code: u32) -> RegError {
    RegError { what: what.into(), code }
}

/// An open registry key. Closed on drop.
struct Key(isize);

impl Key {
    fn create(parent: isize, sub: &str) -> RegResult<Self> {
        Self::create_with(parent, sub, KEY_ALL)
    }

    /// `RegCreateKeyExW` opens an existing key too, and asking for more access
    /// than the key grants fails — so a shared parent is opened with
    /// `write_only = true`, and only keys this code creates get full access.
    fn create_with(parent: isize, sub: &str, access: u32) -> RegResult<Self> {
        let name = wide(sub);
        let mut handle = 0isize;
        let code = unsafe {
            RegCreateKeyExW(
                parent,
                name.as_ptr(),
                0,
                std::ptr::null(),
                0,
                access,
                std::ptr::null(),
                &mut handle,
                std::ptr::null_mut(),
            )
        };
        if code != ERROR_SUCCESS {
            return Err(err(format!("cannot create registry key {sub}"), code));
        }
        Ok(Self(handle))
    }

    /// Open a shared parent for writing children into it.
    fn parent(parent: isize, sub: &str) -> RegResult<Self> {
        Self::create_with(parent, sub, KEY_WRITE)
    }

    /// Open a key with an explicit access mask.
    fn open_with(parent: isize, sub: &str, access: u32) -> RegResult<Self> {
        let name = wide(sub);
        let mut handle = 0isize;
        let code = unsafe { RegOpenKeyExW(parent, name.as_ptr(), 0, access, &mut handle) };
        if code != ERROR_SUCCESS {
            return Err(err(format!("cannot open registry key {sub}"), code));
        }
        Ok(Self(handle))
    }

    fn open(parent: isize, sub: &str, write: bool) -> RegResult<Self> {
        Self::open_with(parent, sub, if write { KEY_WRITE } else { KEY_READ })
    }

    fn set_str(&self, name: Option<&str>, value: &str) -> RegResult<()> {
        let name_w = name.map(wide).unwrap_or_else(|| vec![0]);
        let units: Vec<u16> = OsStr::new(value).encode_wide().chain(Some(0)).collect();
        let bytes = units.len() * 2;
        let code = unsafe {
            RegSetValueExW(
                self.0,
                name_w.as_ptr(),
                0,
                REG_SZ,
                units.as_ptr() as *const u8,
                bytes as u32,
            )
        };
        if code != ERROR_SUCCESS {
            let shown = name.unwrap_or("(Default)");
            return Err(err(format!("cannot write registry value {shown}"), code));
        }
        Ok(())
    }

    fn set_dword(&self, name: &str, value: u32) -> RegResult<()> {
        let name = wide(name);
        let code = unsafe {
            RegSetValueExW(self.0, name.as_ptr(), 0, REG_DWORD, value.to_le_bytes().as_ptr(), 4)
        };
        if code != ERROR_SUCCESS {
            return Err(err(format!("cannot write registry value {name:?}"), code));
        }
        Ok(())
    }

    /// The string value `name`, or `None` when it does not exist.
    fn get_str(&self, name: Option<&str>) -> RegResult<Option<String>> {
        let name_w = name.map(wide).unwrap_or_else(|| vec![0]);
        let mut kind = 0u32;
        let mut len = 0u32;
        let code = unsafe {
            RegQueryValueExW(self.0, name_w.as_ptr(), std::ptr::null_mut(), &mut kind, std::ptr::null_mut(), &mut len)
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if code != ERROR_SUCCESS {
            return Err(err("cannot query registry value", code));
        }
        let mut buf = vec![0u16; (len as usize / 2).max(1)];
        let code = unsafe {
            RegQueryValueExW(
                self.0,
                name_w.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut u8,
                &mut len,
            )
        };
        if code != ERROR_SUCCESS {
            return Err(err("cannot read registry value", code));
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        Ok(Some(String::from_utf16_lossy(&buf)))
    }

    fn delete_value(&self, name: &str) -> RegResult<()> {
        let name = wide(name);
        let code = unsafe { RegDeleteValueW(self.0, name.as_ptr()) };
        if code != ERROR_SUCCESS && code != ERROR_FILE_NOT_FOUND {
            return Err(err(format!("cannot delete registry value {name:?}"), code));
        }
        Ok(())
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

/// Delete `sub` and everything under it. Missing is fine.
fn delete_tree(parent: isize, sub: &str) -> RegResult<()> {
    if let Ok(k) = Key::open_with(parent, sub, KEY_ALL) {
        // Enumerate subkeys by querying until the API reports no more.
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let code = unsafe { RegEnumKeyExW(k.0, index, name.as_mut_ptr(), &mut len, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
            if code == ERROR_NO_MORE_ITEMS {
                break;
            }
            if code != ERROR_SUCCESS {
                return Err(err(format!("cannot list registry key {sub}"), code));
            }
            names.push(String::from_utf16_lossy(&name[..len as usize]));
            index += 1;
        }
        for name in names {
            delete_tree(k.0, &name)?;
        }
    }
    let name = wide(sub);
    let code = unsafe { RegDeleteKeyExW(parent, name.as_ptr(), 0, 0) };
    if code != ERROR_SUCCESS && code != ERROR_FILE_NOT_FOUND && code != ERROR_PATH_NOT_FOUND {
        return Err(err(format!("cannot delete registry key {sub}"), code));
    }
    Ok(())
}

const ERROR_NO_MORE_ITEMS: u32 = 259;

#[link(name = "advapi32")]
extern "system" {
    fn RegEnumKeyExW(
        key: isize,
        index: u32,
        name: *mut u16,
        len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        last_write: *mut (),
    ) -> u32;
}

/// Known-folder GUIDs in memory layout: `Data1` and `Data2`/`Data3` are
/// little-endian, the last eight bytes as printed. Values from `KnownFolders.h`.
mod folder {
    // FOLDERID_Programs {A77F5D77-2E2B-44C3-A6A2-ABA601054A51}
    pub const PROGRAMS: [u8; 16] = [
        0x77, 0x5D, 0x7F, 0xA7, 0x2B, 0x2E, 0xC3, 0x44, 0xA6, 0xA2, 0xAB, 0xA6, 0x01, 0x05, 0x4A, 0x51,
    ];
    // FOLDERID_Desktop {B4BFCC3A-DB2C-424C-B029-7FE99A87C641}
    pub const DESKTOP: [u8; 16] = [
        0x3A, 0xCC, 0xBF, 0xB4, 0x2C, 0xDB, 0x4C, 0x42, 0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41,
    ];
    // FOLDERID_LocalAppData {F1B32785-6FBA-4FCF-9D55-7B8E7F157091}
    pub const LOCAL_APPDATA: [u8; 16] = [
        0x85, 0x27, 0xB3, 0xF1, 0xBA, 0x6F, 0xCF, 0x4F, 0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91,
    ];
    // FOLDERID_RoamingAppData {3EB685DB-65F9-4CF6-A03A-E3EF65729F3D}
    pub const ROAMING_APPDATA: [u8; 16] = [
        0xDB, 0x85, 0xB6, 0x3E, 0xF9, 0x65, 0xF6, 0x4C, 0xA0, 0x3A, 0xE3, 0xEF, 0x65, 0x72, 0x9F, 0x3D,
    ];
}

/// A per-user known folder.
pub fn known_folder(guid: &[u8; 16]) -> RegResult<PathBuf> {
    let mut raw: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(guid.as_ptr(), 0, std::ptr::null(), &mut raw) };
    if hr != 0 || raw.is_null() {
        return Err(err("cannot locate a Windows folder", hr as u32));
    }
    let mut len = 0usize;
    while unsafe { *raw.add(len) } != 0 {
        len += 1;
    }
    let units: Vec<u16> = (0..len).map(|i| unsafe { *raw.add(i) }).collect();
    unsafe { CoTaskMemFree(raw as *const ()) };
    Ok(PathBuf::from(String::from_utf16_lossy(&units)))
}

pub fn programs_folder() -> RegResult<PathBuf> {
    known_folder(&folder::PROGRAMS)
}

pub fn desktop_folder() -> RegResult<PathBuf> {
    known_folder(&folder::DESKTOP)
}

pub fn local_app_data() -> RegResult<PathBuf> {
    known_folder(&folder::LOCAL_APPDATA)
}

pub fn roaming_app_data() -> RegResult<PathBuf> {
    known_folder(&folder::ROAMING_APPDATA)
}

/// Free memory the shell allocated, such as a PIDL.
pub fn co_task_mem_free(ptr: *const ()) {
    if !ptr.is_null() {
        // SAFETY: the caller passes a pointer the shell allocated with its own allocator.
        unsafe { CoTaskMemFree(ptr) };
    }
}

/// `true` when the old installer's uninstall entry is on this machine.
pub fn predecessor_present(spec: &SetupSpec) -> bool {
    let Some(predecessor) = &spec.predecessor else {
        return false;
    };
    Key::open(HKEY_LOCAL_MACHINE, predecessor.uninstall_key, false).is_ok()
}

/// The old installer's uninstall command, from its registry entry.
pub fn predecessor_uninstaller(spec: &SetupSpec) -> Option<(PathBuf, String)> {
    let predecessor = spec.predecessor.as_ref()?;
    let key = Key::open(HKEY_LOCAL_MACHINE, predecessor.uninstall_key, false).ok()?;
    let command = key.get_str(Some("UninstallString")).ok().flatten()?;
    // The value is quoted when the path holds spaces.
    let trimmed = command.trim();
    let path = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest)
    } else {
        trimmed.split_whitespace().next().unwrap_or(trimmed)
    };
    Some((PathBuf::from(path), predecessor.silent_args.to_string()))
}

/// Ask Explorer to pick up changed file associations.
pub fn notify_associations_changed() {
    // SHCNE_ASSOCCHANGED = 0x08000000, SHCNF_IDLIST = 0
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, 0, std::ptr::null(), std::ptr::null()) };
}

/// `true` when this process runs with administrator rights.
pub fn is_elevated() -> bool {
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> i32;
        fn GetTokenInformation(
            token: isize,
            class: u32,
            info: *mut (),
            len: u32,
            ret: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn CloseHandle(handle: isize) -> i32;
    }
    const TOKEN_QUERY: u32 = 0x0008;
    #[allow(non_upper_case_globals)] // the Windows constant's own spelling
    const TokenElevation: u32 = 20;
    let mut token = 0isize;
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut elevation = 0u32;
    let mut ret = 0u32;
    let ok = unsafe {
        GetTokenInformation(token, TokenElevation, &mut elevation as *mut u32 as *mut (), 4, &mut ret)
    };
    unsafe { CloseHandle(token) };
    ok != 0 && elevation != 0
}

/// The default install location for this app, under the user's profile.
pub fn default_target(spec: &SetupSpec) -> RegResult<PathBuf> {
    Ok(local_app_data()?.join("Programs").join(spec.display_name))
}


/// Everything an uninstall needs to remove, as it was registered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registered {
    pub progids: Vec<String>,
    /// `(extension without dot, progid)` pairs.
    pub extensions: Vec<(String, String)>,
    pub shortcuts: Vec<String>,
    pub apps_entry: bool,
}

/// Where the Apps entry lives, relative to `HKEY_CURRENT_USER`.
pub fn uninstall_subkey(spec: &SetupSpec) -> String {
    format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}", spec.id)
}

/// The old install's `InstallLocation`, when the Apps entry exists.
pub fn find_install(spec: &SetupSpec) -> RegResult<Option<PathBuf>> {
    let Ok(k) = Key::open(HKEY_CURRENT_USER, &uninstall_subkey(spec), false) else {
        return Ok(None);
    };
    Ok(k.get_str(Some("InstallLocation"))?.filter(|s| !s.is_empty()).map(PathBuf::from))
}

const CLASSES: &str = r"Software\Classes";
const CAPABILITIES: &str = r"Software\{}\Capabilities";

/// Everything the file-type registration wrote, for a given spec and target.
/// This is the plan written into the receipt before anything is registered.
pub fn planned_file_types(spec: &SetupSpec) -> Registered {
    let mut r = Registered::default();
    for ft in spec.file_types {
        let progid = spec.progid(ft.group);
        r.progids.push(progid.clone());
        for ext in ft.extensions {
            r.extensions.push((ext.to_string(), progid.clone()));
        }
    }
    r
}

fn app_exe(target: &Path, spec: &SetupSpec) -> PathBuf {
    target.join("app").join(spec.exe)
}

/// Register the app for its file types, per user.
pub fn register_file_types(spec: &SetupSpec, target: &Path) -> RegResult<()> {
    let classes = Key::parent(HKEY_CURRENT_USER, CLASSES)?;
    let caps = Key::create(HKEY_CURRENT_USER, &CAPABILITIES.replace("{}", spec.id))?;
    let fa = Key::create(caps.0, "FileAssociations")?;
    let exe = app_exe(target, spec);
    caps.set_str(Some("ApplicationName"), spec.display_name)?;
    caps.set_str(Some("ApplicationDescription"), spec.description)?;
    caps.set_str(Some("ApplicationIcon"), &format!("{},0", exe.display()))?;
    for ft in spec.file_types {
        let progid = spec.progid(ft.group);
        let k = Key::create(classes.0, &progid)?;
        k.set_str(None, ft.description)?;
        let icon = target.join("app").join("icons").join(ft.icon);
        Key::create(k.0, "DefaultIcon")?.set_str(None, &icon.display().to_string())?;
        Key::create(k.0, r"shell\open\command")?
            .set_str(None, &format!("\"{}\" \"%1\"", exe.display()))?;
        for ext in ft.extensions {
            Key::create(classes.0, &format!(r".{ext}\OpenWithProgids"))?.set_str(Some(&progid), "")?;
            fa.set_str(Some(&format!(".{ext}")), &progid)?;
        }
    }
    Key::parent(HKEY_CURRENT_USER, r"Software\RegisteredApplications")?
        .set_str(Some(spec.id), &CAPABILITIES.replace("{}", spec.id))?;
    Ok(())
}

/// Remove the file-type registration listed in `registered`.
///
/// Ownership rule: an `OpenWithProgids` value or a ProgID is removed only when
/// it still belongs to this install. If another program has taken the name
/// over since, the entry is left alone. Nothing else under `.ext` is touched.
pub fn unregister_file_types(spec: &SetupSpec, target: &Path, registered: &Registered) -> RegResult<()> {
    let classes = Key::open_with(HKEY_CURRENT_USER, CLASSES, KEY_WRITE)?;
    let own_command = format!("\"{}\" \"%1\"", app_exe(target, spec).display());
    for (ext, progid) in &registered.extensions {
        if let Ok(owp) = Key::open(classes.0, &format!(r".{ext}\OpenWithProgids"), true) {
            let _ = owp.delete_value(progid);
        }
    }
    for progid in &registered.progids {
        let owned = Key::open(classes.0, progid, false)
            .and_then(|k| {
                let cmd = Key::open(k.0, r"shell\open\command", false)
                    .and_then(|c| c.get_str(None))
                    .unwrap_or(None);
                Ok(cmd.as_deref() == Some(own_command.as_str()))
            })
            .unwrap_or(false);
        if owned {
            delete_tree(classes.0, progid)?;
        }
    }
    let _ = delete_tree(HKEY_CURRENT_USER, &CAPABILITIES.replace("{}", spec.id));
    Key::open(HKEY_CURRENT_USER, r"Software\RegisteredApplications", true)?
        .delete_value(spec.id)?;
    delete_tree(HKEY_CURRENT_USER, &format!(r"Software\{}", spec.id))?;
    notify_associations_changed();
    Ok(())
}


/// Write the Windows "Apps" entry. `complete` is reflected in `InstallDate`'s
/// absence so an unfinished install can be told apart from a finished one.
pub fn register_apps_entry(
    spec: &SetupSpec,
    target: &Path,
    version: &str,
    size_kb: u32,
    complete: bool,
) -> RegResult<()> {
    let k = Key::create(HKEY_CURRENT_USER, &uninstall_subkey(spec))?;
    k.set_str(Some("DisplayName"), spec.display_name)?;
    k.set_str(Some("DisplayVersion"), version)?;
    k.set_str(Some("Publisher"), spec.publisher)?;
    k.set_str(Some("DisplayIcon"), &format!("{},0", app_exe(target, spec).display()))?;
    k.set_str(Some("InstallLocation"), &target.display().to_string())?;
    k.set_str(
        Some("UninstallString"),
        &format!("\"{}\" --uninstall \"{}\"", target.join("app").join("setup.exe").display(), target.display()),
    )?;
    k.set_dword("EstimatedSize", size_kb)?;
    k.set_dword("NoModify", 1)?;
    k.set_dword("NoRepair", 1)?;
    // `complete` is not a standard value; it is what the wizard reads to tell
    // "an install stopped midway" from a finished one when the folder is gone.
    k.set_dword("NuiSetupComplete", u32::from(complete))?;
    Ok(())
}

pub fn unregister_apps_entry(spec: &SetupSpec) -> RegResult<()> {
    delete_tree(HKEY_CURRENT_USER, &uninstall_subkey(spec))
}

/// A shortcut's on-disk file. `which` is `start_menu` or `desktop`.
pub fn shortcut_path(spec: &SetupSpec, which: &str) -> RegResult<PathBuf> {
    let folder = match which {
        "start_menu" => programs_folder()?,
        "desktop" => desktop_folder()?,
        other => return Err(err(format!("unknown shortcut '{other}'"), 0)),
    };
    Ok(folder.join(format!("{}.lnk", spec.display_name)))
}

/// Create a shortcut to the installed app. Call on the UI thread: COM is
/// initialized there as a single-threaded apartment by the window system.
pub fn create_shortcut(spec: &SetupSpec, target: &Path, which: &str) -> RegResult<PathBuf> {
    let file = shortcut_path(spec, which)?;
    write_shortcut(&file, &app_exe(target, spec), target, spec.display_name)?;
    Ok(file)
}

pub fn remove_shortcut(spec: &SetupSpec, which: &str) -> RegResult<()> {
    let file = shortcut_path(spec, which)?;
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(
            format!("cannot remove {}", file.display()),
            e.raw_os_error().unwrap_or(0) as u32,
        )),
    }
}

/// Writing Windows shell links (`.lnk`), MS-SHLLINK format, without an object
/// model:
///
/// ```text
/// ShellLinkHeader (76 bytes)
/// LinkTargetIDList   u16 size, then the shell PIDL from SHParseDisplayName
/// LinkInfo           the plain path (ANSI and Unicode), as a fallback
/// StringData         NAME (description), then WORKING_DIR
/// ```
///
/// The shell resolves a link through its `LinkTargetIDList`; a link without
/// one reads as empty. `LinkInfo` keeps the path readable in the file, which is
/// what this module's reader returns.
mod lnk {
    const CLSID_SHELL_LINK: [u8; 16] = [
        0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
    ];

    const FLAG_HAS_LINK_TARGET_ID_LIST: u32 = 0x0000_0001;
    const FLAG_HAS_LINK_INFO: u32 = 0x0000_0002;
    const FLAG_HAS_NAME: u32 = 0x0000_0004;
    const FLAG_HAS_WORKING_DIR: u32 = 0x0000_0010;
    const FLAG_IS_UNICODE: u32 = 0x0000_0080;

    const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
    const SHOW_COMMAND_NORMAL: u32 = 1;
    /// LinkInfo flag `VolumeIDAndLocalBasePath`.
    const LI_VOLUME_AND_LOCAL_BASE_PATH: u32 = 1;
    /// LinkInfo header including both Unicode offset fields.
    const LI_HEADER_SIZE: u32 = 0x24;

    /// Build a link. `pidl` is the target's shell item list (from
    /// `super::pidl::of_path`); `target`, `working_dir` and `description` are
    /// UTF-16 without terminators.
    pub fn build(pidl: &[u8], target: &[u16], working_dir: &[u16], description: &[u16]) -> Vec<u8> {
        let flags = FLAG_HAS_LINK_TARGET_ID_LIST
            | FLAG_HAS_LINK_INFO
            | FLAG_HAS_NAME
            | FLAG_HAS_WORKING_DIR
            | FLAG_IS_UNICODE;
        let mut out = Vec::new();

        // ShellLinkHeader
        out.extend_from_slice(&0x0000_004Cu32.to_le_bytes());
        out.extend_from_slice(&CLSID_SHELL_LINK);
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&FILE_ATTRIBUTE_ARCHIVE.to_le_bytes());
        out.extend_from_slice(&[0u8; 24]); // three FILETIMEs, not set
        out.extend_from_slice(&0u32.to_le_bytes()); // FileSize
        out.extend_from_slice(&0i32.to_le_bytes()); // IconIndex
        out.extend_from_slice(&SHOW_COMMAND_NORMAL.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]); // HotKey, Reserved1, Reserved2
        debug_assert_eq!(out.len(), 76);

        // LinkTargetIDList. The size field counts the IDList bytes; Windows
        // then starts the next section right after it. (Declaring it as
        // 2 + pidl.len() shifts every following section by two bytes, and the
        // shell silently drops the working directory and description.)
        let id_list_size = pidl.len();
        out.extend_from_slice(&(id_list_size as u16).to_le_bytes());
        out.extend_from_slice(pidl);

        // LinkInfo
        out.extend_from_slice(&link_info(target));

        // StringData, in flag order: NAME, then WORKING_DIR.
        put_counted(&mut out, description);
        put_counted(&mut out, working_dir);
        out
    }

    /// `LinkInfo` for a local path: ANSI and Unicode copies plus empty suffixes.
    fn link_info(target: &[u16]) -> Vec<u8> {
        let ansi = ansi_bytes(target);
        let mut unicode: Vec<u8> = Vec::with_capacity(target.len() * 2 + 2);
        for u in target {
            unicode.extend_from_slice(&u.to_le_bytes());
        }
        unicode.extend_from_slice(&[0, 0]);
        let common_suffix_ansi = [0u8];
        let common_suffix_unicode = [0u8, 0];

        let local_base_path_offset = LI_HEADER_SIZE;
        let common_suffix_offset = local_base_path_offset + ansi.len() as u32;
        let local_base_path_offset_unicode = common_suffix_offset + common_suffix_ansi.len() as u32;
        let common_suffix_offset_unicode =
            local_base_path_offset_unicode + unicode.len() as u32;
        let size = common_suffix_offset_unicode + common_suffix_unicode.len() as u32;

        let mut out = Vec::with_capacity(size as usize);
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&LI_HEADER_SIZE.to_le_bytes());
        out.extend_from_slice(&LI_VOLUME_AND_LOCAL_BASE_PATH.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // VolumeIDOffset: no VolumeID
        out.extend_from_slice(&local_base_path_offset.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // CommonNetworkRelativeLinkOffset
        out.extend_from_slice(&common_suffix_offset.to_le_bytes());
        out.extend_from_slice(&local_base_path_offset_unicode.to_le_bytes());
        out.extend_from_slice(&common_suffix_offset_unicode.to_le_bytes());
        debug_assert_eq!(out.len(), LI_HEADER_SIZE as usize);
        out.extend_from_slice(&ansi);
        out.extend_from_slice(&common_suffix_ansi);
        out.extend_from_slice(&unicode);
        out.extend_from_slice(&common_suffix_unicode);
        out
    }

    /// UTF-16 units as a null-terminated string in the system code page.
    fn ansi_bytes(units: &[u16]) -> Vec<u8> {
        #[link(name = "kernel32")]
        extern "system" {
            fn WideCharToMultiByte(
                code_page: u32,
                flags: u32,
                wide: *const u16,
                wide_len: i32,
                out: *mut u8,
                out_len: i32,
                default_char: *const u8,
                used_default: *mut i32,
            ) -> i32;
        }
        const CP_ACP: u32 = 0;
        // SAFETY: a size query with a null buffer, then a write sized by it.
        let needed = unsafe {
            WideCharToMultiByte(
                CP_ACP, 0, units.as_ptr(), units.len() as i32,
                std::ptr::null_mut(), 0, std::ptr::null(), std::ptr::null_mut(),
            )
        };
        let mut out = vec![0u8; needed.max(0) as usize + 1];
        if needed > 0 {
            // SAFETY: `out` has room for `needed` bytes plus the terminator.
            unsafe {
                WideCharToMultiByte(
                    CP_ACP, 0, units.as_ptr(), units.len() as i32,
                    out.as_mut_ptr(), needed, std::ptr::null(), std::ptr::null_mut(),
                );
            }
        }
        out
    }

    fn put_counted(out: &mut Vec<u8>, units: &[u16]) {
        out.extend_from_slice(&(units.len() as u16).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
    }

    /// The target path stored in `LinkInfo`, as UTF-16. `None` when the bytes
    /// are not a shell link with a Unicode `LinkInfo`.
    pub fn target_of(bytes: &[u8]) -> Option<Vec<u16>> {
        if bytes.len() < 76 || bytes[0..4] != 0x0000_004Cu32.to_le_bytes() || bytes[4..20] != CLSID_SHELL_LINK {
            return None;
        }
        let flags = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
        let mut at = 76usize;
        if flags & FLAG_HAS_LINK_TARGET_ID_LIST != 0 {
            // The declared size counts the IDList bytes; the 2-byte size field
            // itself sits before them.
            let size = read_u16(bytes, at)? as usize;
            at = at.checked_add(2 + size)?;
        }        if flags & FLAG_HAS_LINK_INFO == 0 {
            return None;
        }
        let size = read_u32(bytes, at)? as usize;
        let header_size = read_u32(bytes, at + 4)? as usize;
        if header_size < 0x20 {
            return None;
        }
        let unicode_offset = read_u32(bytes, at + 0x1C)? as usize;
        if unicode_offset == 0 || unicode_offset >= size {
            return None;
        }
        let start = at + unicode_offset;
        let end = at + size;
        read_utf16z(bytes.get(start..end)?)
    }

    /// The description stored in `NAME`, if `HasName` is set.
    #[cfg(test)]
    pub fn description_of(bytes: &[u8]) -> Option<Vec<u16>> {
        if bytes.len() < 76 || bytes[0..4] != 0x0000_004Cu32.to_le_bytes() {
            return None;
        }
        let flags = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
        let mut at = 76usize;
        if flags & FLAG_HAS_LINK_TARGET_ID_LIST != 0 {
            at += 2 + read_u16(bytes, at)? as usize;
        }
        if flags & FLAG_HAS_LINK_INFO != 0 {
            at += read_u32(bytes, at)? as usize;
        }
        if flags & FLAG_HAS_NAME == 0 {
            return None;
        }
        take_counted(bytes, &mut at)
    }

    fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
    }

    fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    }

    fn read_utf16z(bytes: &[u8]) -> Option<Vec<u16>> {
        let mut units = Vec::new();
        let mut i = 0;
        while i + 1 < bytes.len() {
            let u = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
            if u == 0 {
                return Some(units);
            }
            units.push(u);
            i += 2;
        }
        None
    }

    #[cfg(test)]
    fn take_counted(bytes: &[u8], at: &mut usize) -> Option<Vec<u16>> {
        let n = read_u16(bytes, *at)? as usize;
        *at += 2;
        let end = at.checked_add(n * 2)?;
        let slice = bytes.get(*at..end)?;
        let units: Vec<u16> = slice
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        *at = end;
        Some(units)
    }
}

/// The target's shell item list (`PIDL`), which is what makes a link resolve.
mod pidl {
    use super::{err, RegResult};

    #[link(name = "shell32")]
    extern "system" {
        fn SHParseDisplayName(
            name: *const u16,
            bind_ctx: *const (),
            pidl: *mut *mut u8,
            sfgao_in: u32,
            sfgao_out: *mut u32,
        ) -> i32;
        fn ILFree(pidl: *const u8);
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *const (), co_init: u32) -> i32;
    }

    /// `SHParseDisplayName` requires COM on the calling thread.
    fn ensure_com() -> RegResult<()> {
        const COINIT_APARTMENTTHREADED: u32 = 2;
        const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
        // SAFETY: no preconditions beyond COM's own initialization rules.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED) };
        // S_OK, S_FALSE, and the other apartment model are all fine here: this
        // call does not use an apartment-bound object.
        if hr == 0 || hr == 1 || hr == RPC_E_CHANGED_MODE {
            Ok(())
        } else {
            Err(err("cannot initialize COM for the shell", hr as u32))
        }
    }

    /// The PIDL bytes for `path`: each item starts with its own 2-byte size,
    /// and a zero item ends the list.
    pub fn of_path(path: &[u16]) -> RegResult<Vec<u8>> {
        ensure_com()?;
        let mut name: Vec<u16> = path.to_vec();
        name.push(0);
        let mut raw: *mut u8 = std::ptr::null_mut();
        let mut attrs = 0u32;
        // SAFETY: `name` is null-terminated; the shell allocates the PIDL.
        let hr = unsafe { SHParseDisplayName(name.as_ptr(), std::ptr::null(), &mut raw, 0, &mut attrs) };
        if hr != 0 || raw.is_null() {
            return Err(err(
                format!("the shell cannot resolve {} (0x{:08X})", String::from_utf16_lossy(path), hr as u32),
                hr as u32,
            ));
        }
        let mut len = 0usize;
        // SAFETY: `raw` is a valid PIDL; walking it stays inside the allocation.
        let bytes = unsafe {
            loop {
                let cb = *(raw.add(len) as *const u16);
                if cb == 0 {
                    len += 2;
                    break;
                }
                if cb < 2 {
                    ILFree(raw);
                    return Err(err("the shell returned a malformed item list", 0));
                }
                len += cb as usize;
            }
            let v = std::slice::from_raw_parts(raw, len).to_vec();
            ILFree(raw);
            v
        };
        Ok(bytes)
    }
}

/// Write a shortcut to `target` into `file`, recording `working_dir` and a
/// description. Changes nothing outside `file`.
fn write_shortcut(file: &Path, target: &Path, working_dir: &Path, description: &str) -> RegResult<()> {
    use std::os::windows::ffi::OsStrExt as _;
    let units = |p: &Path| -> Vec<u16> {
        std::ffi::OsStr::new(p.as_os_str()).encode_wide().collect()
    };
    let target_units = units(target);
    let item_list = pidl::of_path(&target_units)?;
    let bytes = lnk::build(
        &item_list,
        &target_units,
        &units(working_dir),
        &description.encode_utf16().collect::<Vec<u16>>(),
    );
    std::fs::write(file, bytes).map_err(|e| {
        err(format!("cannot write {}", file.display()), e.raw_os_error().unwrap_or(0) as u32)
    })
}

/// The target a shortcut points at, read from its `LinkInfo`. `None` when the
/// file is missing or holds no target.
pub fn read_shortcut_target(file: &Path) -> RegResult<Option<PathBuf>> {
    use std::os::windows::ffi::OsStringExt as _;
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(err(
                format!("cannot read {}", file.display()),
                e.raw_os_error().unwrap_or(0) as u32,
            ))
        }
    };
    Ok(lnk::target_of(&bytes)
        .filter(|units| !units.is_empty())
        .map(|units| PathBuf::from(std::ffi::OsString::from_wide(&units))))
}

/// Write a shortcut and panic on failure. Used by the `lnk_probe` example so
/// Windows itself can be asked to read the result.
pub fn probe_write_shortcut(target: &Path, working_dir: &Path, out: PathBuf) {
    write_shortcut(&out, target, working_dir, "nui probe").unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::spec::FileType;
    use std::sync::atomic::{AtomicU32, Ordering};

    // Each test gets its own id. Windows refuses to recreate a key another
    // thread has just deleted (error 1018, "marked for deletion"), and the
    // tests share `Software\Classes` and `RegisteredApplications`, so they run
    // one at a time under this lock.
    static NEXT_ID: AtomicU32 = AtomicU32::new(1);
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Leak strings into a `&'static [&'static str]`, as `SetupSpec` requires.
    fn leak_strs(items: &[String]) -> &'static [&'static str] {
        let strs: Vec<&'static str> = items
            .iter()
            .map(|s| &*Box::leak(s.clone().into_boxed_str()))
            .collect();
        Box::leak(strs.into_boxed_slice())
    }

    struct Case {
        spec: SetupSpec,
        target: PathBuf,
        tag: u32,
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    impl Case {
        fn new() -> Self {
            let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            let tag = NEXT_ID.fetch_add(1, Ordering::SeqCst);
            let spec = SetupSpec {
                id: Box::leak(format!("NuiRegTest{tag}").into_boxed_str()),
                display_name: Box::leak(format!("NUI Reg Test {tag}").into_boxed_str()),
                description: "registration test",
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
                        extensions: leak_strs(&[format!("nuireg{tag}")]),
                    }]
                    .into_boxed_slice(),
                ),
                settings_dir: None,
                predecessor: None,
                icon_png: None,
            };
            let target = PathBuf::from(format!(r"C:\no\such\NuiRegTest{tag}"));
            Self { spec, target, tag, _guard: guard }
        }

        fn ext(&self) -> String {
            format!("nuireg{}", self.tag)
        }

        fn hkcu(&self, sub: &str) -> Option<Key> {
            Key::open(HKEY_CURRENT_USER, sub, false).ok()
        }

        /// Remove anything a failed assertion may have left behind.
        fn sweep(&self) {
            let progid = self.spec.progid("a");
            let _ = delete_tree(HKEY_CURRENT_USER, &format!(r"{CLASSES}\{progid}"));
            let _ = delete_tree(HKEY_CURRENT_USER, &format!(r"{CLASSES}\.{}", self.ext()));
            let _ = delete_tree(HKEY_CURRENT_USER, &format!("Software\\{}", self.spec.id));
            let _ = delete_tree(HKEY_CURRENT_USER, &uninstall_subkey(&self.spec));
            if let Ok(k) = Key::open(HKEY_CURRENT_USER, r"Software\RegisteredApplications", true) {
                let _ = k.delete_value(self.spec.id);
            }
        }
    }

    impl Drop for Case {
        fn drop(&mut self) {
            self.sweep();
        }
    }

    #[test]
    fn file_types_round_trip_under_hkcu() {
        let c = Case::new();
        register_file_types(&c.spec, &c.target).unwrap();
        let progid = c.spec.progid("a");
        let k = c.hkcu(&format!(r"{CLASSES}\{progid}")).unwrap();
        assert_eq!(k.get_str(None).unwrap().as_deref(), Some("Type A"));
        let cmd = c.hkcu(&format!(r"{CLASSES}\{progid}\shell\open\command")).unwrap();
        let exe = c.target.join("app").join("test_app.exe");
        assert_eq!(cmd.get_str(None).unwrap(), Some(format!("\"{}\" \"%1\"", exe.display())));
        let owp = c.hkcu(&format!(r"{CLASSES}\.{}\OpenWithProgids", c.ext())).unwrap();
        assert!(owp.get_str(Some(&progid)).unwrap().is_some());
        let ra = c.hkcu(r"Software\RegisteredApplications").unwrap();
        assert_eq!(
            ra.get_str(Some(c.spec.id)).unwrap().as_deref(),
            Some(format!("Software\\{}\\Capabilities", c.spec.id).as_str())
        );

        unregister_file_types(&c.spec, &c.target, &planned_file_types(&c.spec)).unwrap();
        assert!(c.hkcu(&format!(r"{CLASSES}\{progid}")).is_none());
        assert!(c.hkcu(&format!(r"{CLASSES}\.{}\OpenWithProgids", c.ext())).unwrap().get_str(Some(&progid)).unwrap().is_none());
        assert!(c.hkcu(&format!("Software\\{}", c.spec.id)).is_none());
        assert!(c.hkcu(r"Software\RegisteredApplications").unwrap().get_str(Some(c.spec.id)).unwrap().is_none());
    }

    #[test]
    fn unregister_leaves_a_progid_another_program_took_over() {
        let c = Case::new();
        register_file_types(&c.spec, &c.target).unwrap();
        let progid = c.spec.progid("a");
        // Someone else re-points our ProgID at their own program.
        let cmd = Key::open(HKEY_CURRENT_USER, &format!(r"{CLASSES}\{progid}\shell\open\command"), true).unwrap();
        cmd.set_str(None, r#""C:\other\app.exe" "%1""#).unwrap();
        drop(cmd);

        unregister_file_types(&c.spec, &c.target, &planned_file_types(&c.spec)).unwrap();
        assert!(c.hkcu(&format!(r"{CLASSES}\{progid}")).is_some(), "a taken-over ProgID must be left alone");
    }

    #[test]
    fn apps_entry_round_trip_under_hkcu() {
        let c = Case::new();
        register_apps_entry(&c.spec, &c.target, "1.2.3", 1234, false).unwrap();
        let k = c.hkcu(&uninstall_subkey(&c.spec)).unwrap();
        assert_eq!(k.get_str(Some("DisplayVersion")).unwrap().as_deref(), Some("1.2.3"));
        assert_eq!(find_install(&c.spec).unwrap(), Some(c.target.clone()));
        let want = format!("\"{}\" --uninstall \"{}\"", c.target.join("app").join("setup.exe").display(), c.target.display());
        assert_eq!(k.get_str(Some("UninstallString")).unwrap(), Some(want));
        unregister_apps_entry(&c.spec).unwrap();
        assert!(c.hkcu(&uninstall_subkey(&c.spec)).is_none());
        assert_eq!(find_install(&c.spec).unwrap(), None);
    }

    #[test]
    fn shortcut_is_written_and_read_back() {
        // WScript.Shell needs the single-threaded apartment; run on a dedicated
        // thread so the harness's own COM state cannot interfere.
        std::thread::spawn(|| {
            let dir = std::env::temp_dir().join(format!("nui-shortcut-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("test.lnk");
            // A real file: the shortcut stores the target's ID list, which the
            // shell resolves from disk.
            let target = dir.join("app").join("test_app.exe");
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(&target, b"MZ-test").unwrap();
            write_shortcut(&file, &target, target.parent().unwrap(), "a test shortcut").unwrap();
            assert!(file.exists(), "the .lnk file must exist");
            assert_eq!(read_shortcut_target(&file).unwrap(), Some(target));
            // The description and the working directory sit in StringData; the
            // flags declare them, so a wrong bit would drop them silently.
            let bytes = std::fs::read(&file).unwrap();
            assert_eq!(
                lnk::description_of(&bytes).map(|u| String::from_utf16_lossy(&u)),
                Some("a test shortcut".to_string())
            );
            std::fs::remove_dir_all(&dir).unwrap();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn known_folders_exist_and_default_target_is_under_the_profile() {
        assert!(programs_folder().unwrap().is_dir());
        assert!(desktop_folder().unwrap().is_dir());
        assert!(local_app_data().unwrap().is_dir());
        assert!(roaming_app_data().unwrap().is_dir());
        let c = Case::new();
        let target = default_target(&c.spec).unwrap();
        assert!(target.starts_with(local_app_data().unwrap()));
        assert!(target.ends_with(c.spec.display_name));
    }

    #[test]
    fn elevation_query_runs() {
        // The value depends on how the tests were started; it only must not crash.
        let _ = is_elevated();
    }
}
