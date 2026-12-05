//! What an app declares about itself for the installer. One compiled-in
//! `SetupSpec` per app; the shell owns everything else.

/// Where updates come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateSource {
    /// GitHub releases of `owner/repo`. The repository must be public: the
    /// updater reads the release page, never the API, and sends no token.
    Github {
        repo: &'static str,
    },
}

/// One file type: a ProgID shared by one or more extensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileType {
    /// ProgID suffix. The ProgID is `<id>.<group>`, e.g. `SoundAppR.mp3`.
    pub group: &'static str,
    /// Friendly name shown by Explorer, e.g. "MP3 Audio File".
    pub description: &'static str,
    /// Icon file name inside `app\icons\`, e.g. `mp3.ico`.
    pub icon: &'static str,
    /// Extensions without the dot.
    pub extensions: &'static [&'static str],
}

/// An older installer this one replaces on first install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Predecessor {
    /// Uninstall key of the old install, under `HKLM`, e.g.
    /// `Software\Microsoft\Windows\CurrentVersion\Uninstall\{...}_is1`.
    pub uninstall_key: &'static str,
    /// Arguments for the old uninstaller's silent mode.
    pub silent_args: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupSpec {
    /// Stable id: registry key names, the Apps entry, the default folder name.
    /// Letters and digits only, e.g. `SoundAppR`.
    pub id: &'static str,
    pub display_name: &'static str,
    /// One line for the Apps entry and the Default apps page.
    pub description: &'static str,
    pub publisher: &'static str,
    /// File name of the app's exe inside `app\`, e.g. `soundapp_r.exe`.
    pub exe: &'static str,
    /// The key the app passes to `single_instance::claim`, so setup can hold
    /// the same gate during an update.
    pub instance_key: Option<&'static str>,
    /// Start the app after an install or an update. `false` only in tests.
    pub launch_after: bool,
    pub update: Option<UpdateSource>,
    pub file_types: &'static [FileType],
    /// May start with `%APPDATA%` or `%LOCALAPPDATA%`. Removed on uninstall
    /// unless the user keeps their settings.
    pub settings_dir: Option<&'static str>,
    pub predecessor: Option<Predecessor>,
    /// The app icon as PNG bytes (`include_bytes!`). Shown at 2.2rem with its
    /// alpha; without it the window draws a themed placeholder tile instead.
    pub icon_png: Option<&'static [u8]>,
}

impl SetupSpec {
    pub fn progid(&self, group: &str) -> String {
        format!("{}.{}", self.id, group)
    }

    pub fn app_title(&self, version: &str) -> String {
        format!("{} {}", self.display_name, version)
    }
}
