# Spec — `nui_shell::setup`: installer, updater, uninstaller

Status: **draft v3** (2026-12-05). Not implemented.
Target: `herrbasan/nUI_rust`, crate `nui-shell`. First consumer: `soundApp_R`.

For soundApp_R this replaces the Inno Setup 6 installer — an admin install into
`C:\Program Files\SoundApp R` with 91 extensions in 7 file types (203 registry
entries generated from `installer/file-associations.json`) and no auto-update —
and adds the auto-update the old Electron SoundApp had through Squirrel.Windows.

The setup text is English, like the app's own UI.

## 1. Goals

| # | Goal |
|---|---|
| G1 | One setup binary per app that installs, updates and uninstalls, drawn with nui and the nui chrome. No external installer tool. |
| G2 | Safe updates. The running version is never overwritten in place; a failed update leaves the installed version working. |
| G3 | File types are registered by the installer from the app's spec. App code never writes the registry. |
| G4 | The install target is chosen in the UI. The default target needs no admin rights. |
| G5 | Updates come from a GitHub release. The release is the package; `latest.json` carries the version info. |
| G6 | Near-zero per-app code. The shell owns the mechanics; the app declares what it is. |
| G7 | Zero new dependencies. Win32 calls are declared by hand, as in `single_instance.rs` and `frame_ticker.rs`. |

## 2. Non-goals (v1)

- Choosing single file types in the UI. There is one option, on by default.
- Making the app the *default* handler for a file type. Windows 10 and 11 block
  programs from doing that silently
  ([Mozilla: setting the default browser, `UserChoice`](https://firefox-source-docs.mozilla.org/widget/windows/shell/set-default.html)).
  The installer registers the app so it appears under *Open with*; the default
  stays the user's choice in Windows Settings.
- Delta downloads, update channels, staged rollouts, code signing, MSI/MSIX.
- Translations.
- Other platforms. Windows only, like `single_instance`.

## 3. Decisions

| # | Decision | Why |
|---|---|---|
| D1 | **Per-user install only.** A folder that needs admin rights is refused with a reason; `C:\Program Files` is out. A setup started "as administrator" is refused too. | No elevation means no UAC prompt, on install or on any update. An elevated setup would also write the registering user's registry and shortcuts into the administrator's profile. Machine-wide installs double the registration code for a single-user machine. |
| D2 | **An update found at startup shows a dialog** (Update / Later), like the old SoundApp. | Requested: "works like auto-update in the old soundApp". |
| D3 | **`latest.json` replaces Squirrel's `RELEASES`.** It is read from the release page, not from the GitHub API. | No API rate limit (60 requests per hour per address), and the version comes from the document instead of being guessed from the tag name. |
| D4 | **The downloaded update is the same `setup.exe` that is on the release page.** No second package format. | One artifact to build, upload and test. |
| D5 | **Settings live outside the replaced folder.** Installed builds of soundApp_R keep settings in `%APPDATA%\SoundAppR`. | Today the app writes `user.json` next to the exe whenever that folder is writable. Under this layout that folder is replaced on every update. See §12. |
| D6 | **The old Inno install is removed by the new setup**, as a pre-ticked option on the first install. | Otherwise two "SoundApp R" entries appear in Windows › Apps and the old machine-wide registrations remain. |
| D7 | **`app\` belongs to the installer only.** An update replaces the folder completely; a file the user put there goes with it. | Carrying stray files into the new version means deciding file by file what is stray, and handling copy failures mid-update. Settings have their own place (D5). |
| D8 | **The receipt is written once, up front**, listing everything the installer is about to register, with `complete: false`. The last step flips it to `true`. | Registry writes are idempotent, so the plan can be the record. Rewriting after every step adds failure points without adding safety. |
| D9 | **Registration is re-applied on every update** from the spec, instead of comparing old and new registrations. | Idempotent, and it cannot lose track of an entry. |
| D10 | **The setup binary lives in its own crate**, not as a second target of the app crate. | The app's build script links the FFmpeg and FluidSynth DLLs into everything the package builds. Measured: `soundapp_r.exe` imports eight DLLs from its folder; `nui_demo.exe` (nui and nui-shell only) imports none. A setup built inside the app package would not start outside `app\`. |

## 4. Architecture

```
release build ──► nui-pack ──► SoundAppR-0.2.9-setup.exe + latest.json ──► GitHub release
                                    │                                         │
        first install (wizard) ◄─────┘                                         │
                                             │                                 │
   running app ── update::check ──────────────┼─────────────────────────────────┘
        │          newer version: dialog, download, checksum
        │
        └─ start setup.exe --apply <target> --wait-pid <pid>  →  app saves and exits
                                                                        │
                                setup waits, extracts to app.new, swaps ┴ starts the new app
```

| Module | Runs in | Job |
|---|---|---|
| `setup` | the per-app setup binary | Wizard, first install, update apply, uninstall. Everything that changes the system. |
| `update` | the app | Check, download, checksum, update dialogs, hand-over to setup. |
| `registration` | setup only | Registry, shortcuts, the Windows › Apps entry. |
| `nui-pack` | build machine | Append the payload to the setup binary; write `latest.json`. |

New files in `crates/nui-shell/src/`:

```
setup/mod.rs         modes, the setup event loop, the flows of §8
setup/spec.rs        SetupSpec, FileType, Predecessor
setup/payload.rs     trailer, payload header, file table, chunked compression (§5)
setup/install.rs     install / apply / uninstall state machines, the receipt
setup/ui.rs          the pages of §8 and the appendix
registration.rs      registry, shortcuts, Apps entry (§9)
update/mod.rs        the app-side controller (§10)
update/http.rs       WinHTTP
hash.rs              SHA-256, shared by setup and update
json.rs              a small JSON reader and writer
bin/nui-pack.rs      the pack command (§11)
```

All of it behind `#[cfg(target_os = "windows")`.

The per-app setup binary is the shell's setup code plus one compiled-in
`SetupSpec`, in a crate of its own (D10). It uses the same resource script as
the app exe, so it carries the app's icon.

## 5. Package format

### 5.1 `setup.exe`

```
┌──────────────────────────────┬────────────────────────────────┬──────────┐
│ PE image                     │ payload                        │ trailer  │
│ setup code + SetupSpec       │ header · file table · chunks   │ 56 bytes │
│ + app icon and version info  │                                │          │
└──────────────────────────────┴────────────────────────────────┴──────────┘
```

All integers are little-endian.

Trailer, the last 56 bytes of an unsigned file:

| Field | Type | Content |
|---|---|---|
| magic | 8 bytes | `NUISET01` |
| offset | u64 | where the payload starts (= size of the PE image) |
| length | u64 | payload size in bytes |
| sha256 | 32 bytes | SHA-256 of the payload |

A signed file has its certificate table after the overlay. The trailer is then
the 56 bytes that end where the certificate table begins. That position is in
the PE header's security directory entry, which holds a file offset.
`nui-pack` pads the file with zeros to a multiple of 8 before appending the
trailer, because a certificate table must start 8-byte aligned. This keeps
"pack, then sign" possible later: a signature covers everything before the
certificate table, payload included.

Payload:

```
header     app version (len u8 + UTF-8) · algorithm u8 · chunk size u32 ·
           file count u32 · total uncompressed size u64
file table per file: path (len u16 + UTF-8, "/"-separated, relative to app\)
                    · size u64 · offset u64 · sha256
chunks     per chunk: compressed length u32, then the bytes
```

- A file's `offset` is its start in the uncompressed stream, so a file can
  begin in the middle of a chunk.
- The files are laid out in file-table order and cut into chunks of
  `chunk size` uncompressed bytes (4 MiB). Each chunk is compressed on its own,
  so extraction needs about 10 MB of memory whatever the payload size.
- Compression is Windows' own: `Compress` / `Decompress` from `Cabinet.dll`
  (compression API, Windows 8 and later, buffer mode). The algorithm is a
  header field: `1` = `COMPRESS_ALGORITHM_XPRESS_HUFF`, `2` =
  `COMPRESS_ALGORITHM_LZMS`.
- `Compress` can return more bytes than went in, for a chunk that does not
  compress. `nui-pack` asks for the size first (`Compress` with a null buffer)
  and sizes the output buffer from the answer. Measured on incompressible
  4 MiB: XPRESS_HUFF needs 28 bytes more, LZMS 280.
- Every file's SHA-256 is checked after extraction. A wrong chunk therefore
  cannot turn into a wrong file on disk.


### 5.2 `latest.json`

Uploaded next to the setup file on every release:

```json
{
  "version": "0.2.9",
  "tag": "v0.2.9",
  "file": "SoundAppR-0.2.9-setup.exe",
  "sha256": "<64 hex characters: the whole setup file>",
  "size": 91234567,
  "install_size": 123456789
}
```

| Field | Content |
|---|---|
| `version` | `major.minor.patch` |
| `tag` | the release tag the file is on |
| `file` | the setup file's name: letters, digits, `.` and `-` only |
| `sha256` | SHA-256 of the whole setup file |
| `size` | the setup file's size in bytes |
| `install_size` | the payload's total uncompressed size |

Two URLs, both on `github.com`, neither on the API:

| Purpose | URL |
|---|---|
| Check | `https://github.com/<repo>/releases/latest/download/latest.json` |
| Download | `https://github.com/<repo>/releases/download/<tag>/<file>` |

- "Latest" is the release GitHub marks as latest: not a draft, not a
  pre-release. A missing asset answers 302 and then 404, so the final status of
  the redirect chain is what counts.
- The download URL is pinned to the tag. A release published between the check
  and the download cannot pull the file away.
- No token is needed: `herrbasan/soundApp_R` is public (checked 2026-12-05: an
  anonymous request for a release asset redirects to the file). A private
  repository would need a token; not supported in v1.

### 5.3 What the checksum proves

The SHA-256 proves the download is the file the release published. It does not
prove who published it: the document and the file come from the same place.
Only transport security (HTTPS) stands between a tampered release and the app.
Code signing is the real answer and a later decision (§15, R1).

## 6. Install layout

```
<target>\                      chosen in the setup UI, stored as a long path
├─ app\                        replaced as a whole on every update
│  ├─ soundapp_r.exe
│  └─ …                        everything make-dist.ps1 assembles
├─ install.json                the receipt (§6.1)
├─ app.new\                    an update being extracted
├─ app.old\                    the previous version, during a swap
└─ update\                     a downloaded update, plus ready.json once verified
```

- Default `<target>`: the user's `LocalAppData` folder, known-folder API, plus
  `Programs\<display name>`.
- `uninstall.exe` is not stored. Windows › Apps starts
  `setup.exe --uninstall` through the setup command registered there (§8.3).
- Shortcuts, file types and the Apps entry all point at
  `<target>\app\<exe>`. That path never changes, so an update never rewrites
  them and a taskbar pin keeps working.
- `app\` is the installer's (D7). Nothing the app writes at runtime may live
  there; the installer's own log is `%TEMP%\<id>-setup.log`.

### 6.1 The receipt, `install.json`

```json
{
  "id": "SoundAppR",
  "version": "0.2.9",
  "target": "C:\\Users\\dave\\AppData\\Local\\Programs\\SoundApp R",
  "installed": "2026-12-05T07:30:00Z",
  "complete": false,
  "options": { "file_types": true, "start_menu": true, "desktop": false },
  "files": ["soundapp_r.exe", "avcodec-62.dll"],
  "registered": {
    "progids": ["SoundAppR.mp3", "SoundAppR.m4a"],
    "extensions": [["mp3", "SoundAppR.mp3"], ["m4a", "SoundAppR.m4a"]],
    "shortcuts": ["start_menu"]
  }
}
```

- `extensions` holds `[extension, progid]` pairs.
- `registered` is the plan as well as the record (D8): it is complete before
  the first registration is written. The uninstaller and the undo of a failed
  install remove exactly this list. An entry is skipped when it no longer
  points at this install — another program has taken the name over.
- "Installed" means a receipt with `complete: true`.
- Writing is atomic: a new file, then a rename over the old one.

### 6.2 On-disk states

| State on disk | Meaning | Finished by |
|---|---|---|
| no `install.json` | not installed | — |
| receipt, `complete: false`, no `app\` | a first install stopped during extraction | the wizard offers *Remove the unfinished installation* |
| receipt, `complete: false`, `app\` present | a first install stopped during registration | same |
| receipt, `complete: true` | installed | — |
| `app\` + `app.new\` | an update stopped before the swap; old version intact | the next app start deletes `app.new\` |
| receipt + `app.new\` + `install.pending.json` | the swap is imminent or under way | see below |
| `app.old\` + receipt + pending receipt, no `app\` | stopped between the two renames | the wizard completes the swap: `app.new` → `app`, pending receipt → receipt, then registration |
| `app\` + `app.old\` + pending receipt | swap done, receipt not yet promoted | the next app start promotes the receipt and deletes `app.old\` |
| `update\ready.json` | an update is downloaded and verified | the next app start applies it |

Rules for whoever finishes:

- A pending receipt is promoted **only when `app\` exists and `app.new\` does
  not**. Otherwise the swap never completed: `app.new\` and the pending receipt
  are deleted together, and the old receipt stays.
- The app's startup cleanup (§9.1) does file operations only. Registry work is
  left to the setup program, which re-applies the whole registration (D9), so
  nothing has to remember how far a refresh got.

## 7. The setup program

### 7.1 Start-up

Every mode does three things first:

1. Set the process's current directory to `%TEMP%`, so the setup never holds
   the install folder or the folder it was started from.
2. Refuse to run with administrator rights (D1): "Start this setup without
   administrator rights."
3. Claim the named mutex `Local\nui-setup-<id>`. A second instance stops with
   "Setup is already running."

The setup window uses the CPU renderer, the safe choice on a machine without a
GPU or over a remote desktop.

### 7.2 Modes

| Command line | Mode |
|---|---|
| *(none)*, payload attached | Wizard (§7.3) |
| `--uninstall <target>` | Uninstall (§7.6) |
| `--uninstall <target> --silent [--keep-settings]` | Uninstall without a window, for scripts |
| `--finish-uninstall <target> <parent-pid>` | Uninstall, second stage (§7.6) |
| `--apply <target>` [`--wait-pid <pid>`] [`--launch-args <json array>`] | Update apply (§7.5) |
| `--install <target> [--no-file-types] [--no-shortcuts] [--desktop-shortcut]` | Install without a window, for scripts and tests |
| `NUI_CRASH_AFTER=<n>` in the environment | Test hook: `abort()` after step `n` of the install, so the state a crash leaves can be inspected |
| `--screenshot <file>` | Cloaked capture of the current page |

A headless run exits `0` on success and `1` on failure, with the reason on
stderr; the GUI's error page is not involved.

The installed copy with no payload is never started interactively, so no mode
is chosen by its absence.

### 7.3 Wizard — what the first screen offers

The wizard finds an existing install through
`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\<id>\InstallLocation`.
Without that value, it looks in the default `<target>`.

| Found on this machine | The window shows |
|---|---|
| not installed | Options page (first install) |
| unfinished installation | "An earlier installation was not completed." — Remove · Close |
| installed, same version | "SoundApp R 0.2.9 is installed." — Reinstall · Uninstall · Close |
| installed, other version | "0.2.8 is installed. This setup contains 0.2.9." — Update · Uninstall · Close |
| interrupted swap (§6.2) | "An update was interrupted." — Finish · Close |
| predecessor (§12.2) | an extra pre-ticked line on the Options page |

Update and Reinstall run the apply flow of §7.5 with no pid to wait for. If the
app is running, the window asks for it to be closed first (§7.6, step 1).

### 7.4 First install

The Options page validates before anything is written. `Install` stays disabled
while the target:

- needs admin rights (probe: create and delete a file in the nearest existing
  parent folder), or
- is a drive root, or
- holds `app.new`, `app.old`, `update` or `install.pending.json` — the residue
  of an interrupted run.

Other files in the target are allowed: "This folder already contains files.
They will not be changed or removed." That includes an `app\` folder left by an
uninstall that kept user files: refusing it would make "uninstall, then install
again" impossible, and extraction only writes the files it ships. Found by
trying that sequence on this machine, 2026-12-05.

| # | Step | On failure |
|---|---|---|
| 1 | Write the receipt with `complete: false`, the Apps entry (§8.3), and `app\`. The Apps entry is what the next wizard run looks for (§7.3), so a crash in any folder, default or custom, is found. | Remove all three. |
| 2 | Remove the predecessor, if ticked (§12.2). | Report it; continue. |
| 3 | Extract the payload into `app\`, checking every file's SHA-256. | Undo. |
| 4 | Registration, per options: file types, then shortcuts. (The Apps entry exists since step 1; its size value is completed here.) | Undo. |
| 5 | Flip the receipt to `complete: true`. | Undo. |

"Undo" removes what the receipt lists and what step 1 created, and returns to
the Options page with the reason. If the process dies instead, the receipt
stays and the next wizard run offers to remove it.

The header's close button cancels during step 3 (same undo) and is disabled
from step 4 on, which takes under a second.

### 7.5 Update apply

Started by the app (§9.5) or by the wizard.

| # | Step | On failure |
|---|---|---|
| 1 | Check the payload's SHA-256 from the trailer. Check free space: the payload's uncompressed size plus 10 % against the free space on the target volume. | "The update file is damaged." / "Not enough space." Nothing was closed or changed. With `--wait-pid`: delete `update\ready.json`, wait for that process to exit, then start the installed app. Exit 3 or 4. |
| 2 | Delete `update\ready.json`. The update is no longer pending from here on. | — |
| 3 | Take the app's single-instance mutex, by name (`instance_key`), with a plain `CreateMutexW`; a mutex that already exists is still acquired, and the handle is kept. The app holds this mutex until it exits. A shortcut clicked from now on forwards to a pipe nobody reads and exits: no copy of the app can start mid-update. | Without an `instance_key` (tests), a launch makes step 8 fail and roll back. |
| 4 | If a `pid` was given: "Waiting for SoundApp R to close…" until that process is gone. A pid that no longer exists counts as closed. Limit: 60 s. | Release the mutex. "SoundApp R did not close." Exit 2. |
| 5 | Delete a stale `app.new\`. Extract into `app.new\`; check every file's SHA-256. | Remove `app.new\`. Release the mutex, relaunch, show the error. Exit 5. |
| 6 | Write `install.pending.json`: the receipt the new version will have. | As step 5. |
| 7a | Delete a stale `app.old\`. Rename `app` → `app.old`, retried for up to 10 s because a program can hold a file open. | As step 5. |
| 7b | Rename `app.new` → `app`, once. | Rename `app.old` back at once, then as step 5. |
| 8 | Registration from the new spec (D9). | Continue: the app is updated. The window reports it; the next update or wizard run re-applies it. |
| 9 | Rename `install.pending.json` → `install.json`. Delete `app.old\` (best effort). | — |
| 10 | Release both mutexes: the app's, then `Local\nui-setup-<id>`. Start `<target>\app\<exe>`, passing `--launch-args` through. Exit 0. | — |

Rules that hold for the whole flow:

- **Nothing is closed or changed before step 5.** A failure there leaves the
  install as it was. From step 1 on, a failure with `--wait-pid` waits for the
  old process to exit and then starts the installed app, so the user never ends
  up with no app running.
- **`ready.json` is gone before anything else can fail after the app has
  exited** (steps 1 and 2), so a failing update cannot repeat at every launch.
- **The app's mutex is held from step 3 until step 10**, and the setup's own
  mutex is released before any app is started. An app started while a mutex is
  still held would stop at once or skip its cleanup.
- **A failed apply is not retried by itself.** `ready.json` is gone (step 2).
  The next check finds the update again, sees that `update\<file>` has the
  checksum the manifest names, and offers the dialog without downloading twice.
- **After step 5, a failure restarts the installed app** unless a copy is
  already running. The user closed the app for this update; it is started again
  for them.
- **The mutex is released before any app is started**, here and in every error
  path, or the started app would forward to it and exit at once.
- The window in step 7 with no `app\` is two consecutive calls. Only the first
  rename is retried, so the window never stretches. If the rollback rename
  fails too, the window says the files are in an unusual state and that
  running setup again repairs it (§6.2).

`update\` is not deleted here: the setup program is running inside it. The app
removes the folder at its next start (§9.1).

Exit codes: `0` ok · `2` app did not close · `3` payload damaged · `4` no space
· `5` extraction failed · `6` swap failed (rolled back).

### 7.6 Uninstall

```
Remove SoundApp R 0.2.9 from this computer?
[x] Keep my settings  (%APPDATA%\SoundAppR)

This also keeps the SoundFonts you put in that folder.

                               Cancel   Remove
```

| # | Step |
|---|---|
| 1 | If a process whose image path is `<target>\app\<exe>` is running: "SoundApp R is running." with a *Close it* button. The button ends that process and waits until it is gone. It is needed because closing the window only hides an app that keeps running in the tray. What that loses is the window placement, which the app saves on exit; every setting is saved when it changes. |
| 2 | Remove what the receipt lists: shortcuts, then file types, then the Apps entry, striking each as it goes. Ask Explorer to refresh its associations. |
| 3 | **Move the running program out of the install tree first**, when it is `<target>\app\setup.exe`: move it to `%TEMP%\<id>-uninstall.tmp.exe`. A running exe can be moved, not deleted (measured 2026-12-05). |
| 4 | Delete the files the receipt lists, except `setup.exe`, then every folder in `app\` that is empty. Delete `app.new\`, `app.old\`, `update\`, `install.pending.json`, `install.json`. |
| 5 | Unless *Keep my settings* is ticked: remove `settings_dir`. |
| 6 | Release `Local\nui-setup-<id>`. Start the moved copy with `--finish-uninstall <target> <own pid>`, and exit. |

A file in `app\` that the receipt does not list is left alone, with the
message "Some files were left in \<target\>." and an *Open folder* button.

**Finishing.** The first stage cannot remove the folder it sits in, or its own
file, while it runs. So the moved copy, started in step 6, does the last three
things:

1. Wait for the first stage's pid to exit.
2. Remove `app\` and `<target>`, each only if it is empty.
3. Exit.

The copy is `%TEMP%\<id>-uninstall.tmp.exe`. A running exe cannot delete its
own file, not with any flag (measured: access denied, from the process itself
and from another one). So it stays in `%TEMP%` until something removes it,
which is what every installer leaves behind; Windows' own Storage Sense cleans
`%TEMP%`, and the next run of setup deletes any `%TEMP%\<id>-uninstall.tmp.exe`
it finds. No helper process and no reboot.

If the move in step 3 fails, steps 4 and 5 still run, `setup.exe` and `app\`
stay, and the message names what was left with an *Open folder* button.

## 8. System integration

All registration is per user: `HKCU` and per-user known folders.

### 8.1 File types

For soundApp R, `id` = `SoundAppR`. Written under `HKCU\Software\Classes`:

| Key | Value |
|---|---|
| `SoundAppR.mp3` | (Default) = `MP3 Audio File` |
| `SoundAppR.mp3\DefaultIcon` | (Default) = `<target>\app\icons\mp3.ico` |
| `SoundAppR.mp3\shell\open\command` | (Default) = `"<target>\app\soundapp_r.exe" "%1"` |
| `.mp3\OpenWithProgids` | value `SoundAppR.mp3` = empty, for each of the 91 extensions |
| `HKCU\Software\SoundAppR\Capabilities\FileAssociations` | value `.mp3` = `SoundAppR.mp3`, for each extension |
| `HKCU\Software\SoundAppR\Capabilities` | `ApplicationName`, `ApplicationDescription`, `ApplicationIcon` |
| `HKCU\Software\RegisteredApplications` | value `SoundAppR` = `Software\SoundAppR\Capabilities` |

- This is the set the Inno script writes today, moved to the user hive. The
  user hive wins over the machine hive wherever both set the same value.
- It needs no administrator rights. Checked 2026-12-05 in a process without
  them: all five kinds of writes succeeded, and the ProgID and the
  `OpenWithProgids` value were visible through the merged `HKCR` view Explorer
  reads. M1 checks the Explorer surface itself: the *Open with* menu and the
  Default apps page.
- Two things are never written: the default value of `.mp3`, and `UserChoice`.
  Either would try to make the app the default handler
  ([Microsoft: register a file type](https://learn.microsoft.com/en-us/windows/win32/shell/how-to-register-a-file-type-for-a-new-application)).
  An empty default is as bad as a full one: it blanks the machine-wide value
  (measured on this machine, where `.mp3` is affected that way).
- After writing or removing: `SHChangeNotify(SHCNE_ASSOCCHANGED)`, which asks
  Explorer to refresh its icons and *Open with* entries.
- ProgID removal follows Microsoft's advice: remove the ProgID and its
  `OpenWithProgids` values, and leave the rest of `.ext` alone.

### 8.2 Shortcuts

Created in the user's Start-menu *Programs* folder and on the Desktop. Both
come from `SHGetKnownFolderPath` (`FOLDERID_Programs`, `FOLDERID_Desktop`), not
from environment variables: the Desktop is often redirected to OneDrive.

The `.lnk` is **written directly** in the MS-SHLLINK format — a 76-byte header,
a `LinkTargetIDList`, a `LinkInfo` and the `StringData` — with no shell object
model. Two details are load-bearing and were measured:

- **The target's PIDL is mandatory.** `SHParseDisplayName` produces it, and it
  goes into `LinkTargetIDList`. A link without one reads as empty: Windows has
  no target.
- **`LinkTargetIDList`'s size field counts the item list only, not the two-byte
  field itself.** Declaring `2 + len` shifts every following section by two
  bytes and Windows silently drops the working directory and description.

The file must be written **after** the exe exists: `SHParseDisplayName`
resolves a real path. In the install flow that is already the case (step 4
runs after extraction).

Target `<target>\app\<exe>`, icon from the exe, working folder `<target>`.
`SHParseDisplayName` needs COM on the calling thread; any apartment will do,
so this runs on the setup's UI thread.

No explicit AppUserModelID: the apps do not set one (`install_taskbar_group`
only groups minimize and restore), so Windows identifies them by exe path, and
the shortcut's target is that same path
([Microsoft: AppUserModelIDs](https://learn.microsoft.com/en-us/windows/win32/shell/appids)).

Verified 2026-12-05 by asking Windows itself: `WScript.Shell` reads back the
target, the working directory and the description, and the link launches.

### 8.3 Windows › Apps

`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\SoundAppR`:

| Value | Content |
|---|---|
| `DisplayName` | `SoundApp R` |
| `DisplayVersion` | `0.2.9` |
| `Publisher` | from the spec |
| `DisplayIcon` | `<target>\app\<exe>,0` |
| `InstallLocation` | `<target>` |
| `UninstallString` | `"<target>\app\setup.exe" --uninstall "<target>"` |
| `EstimatedSize` | payload size in KB |
| `NoModify`, `NoRepair` | 1 |

`UninstallString` names `setup.exe` inside `app\`: a copy of the setup program
without payload is part of every payload. The first install writes this key
with `complete: false` on the way, so a crash in a custom folder is found by
the next wizard run (§7.3).

### 8.4 Folder picker

The path field is editable, and *Browse…* opens the shell's folder dialog
(`SHBrowseForFolderW` with `BIF_RETURNONLYFSDIRS | BIF_EDITBOX |
BIF_NEWDIALOGSTYLE`), on the UI thread. The plain function form is used rather
than the `IFileOpenDialog` COM object: it needs no hand-written vtables.

## 9. Update — the app side

### 9.1 Controller

`nui_shell::update::Controller` owns the whole flow. The app creates it when
all of these hold:

- the run is a normal launch (soundApp_R: `exclusive_launch`),
- `single_instance::claim` returned `true`, so this is the only copy, and
- the app is installed: `exe.parent()` is named `app`, `exe.parent().parent()`
  holds `install.json`, and the exe's file name is the one in the spec.

Otherwise there is no controller: a build tree or the portable zip does not
check for updates.

At creation the controller runs the startup cleanup, and only if it can create
`Local\nui-setup-<id>` itself — no setup program is running. If it cannot, it
does nothing: an update is in progress.

| Found | Action |
|---|---|
| `app\` + `app.new\` | delete `app.new\` and `install.pending.json` |
| `app\` + `app.old\`, no `app.new\` | rename the pending receipt into place if there is one; delete `app.old\` |
| `app.old\` and no `app\` | leave it: the wizard finishes this (§6.2) |
| `update\` without `ready.json` | delete |
| `update\ready.json` | apply the update now |

*Apply now*: release `Local\nui-setup-<id>` **first**. Check the setup file's
SHA-256 against `ready.json`; on a mismatch delete `ready.json` and start
normally. Check free space. Start `update\<file>` with `--apply <target>
--wait-pid <own pid> --launch-args <the arguments this process was started
with>`, with `%TEMP%` as the working folder, and exit before any window
appears. If the start fails, the app starts normally and the next check offers
the update again.

The launch arguments are passed through, so a file the user double-clicked
opens in the new version.

**Mutex lifetime.** The app holds `Local\nui-setup-<id>` only while the
startup cleanup runs, and releases it before anything else: an update handed
to setup, the *Restart* button, a wizard, an uninstall. It never holds the
setup's mutex while the app is open. (The app's own `Local\<instance_key>` is
different: the app holds that one for as long as it runs, which is what setup
step 3 of §7.5 relies on.)

### 9.2 Check

- Automatic: once per launch, 2 s after the first presented frame, on a
  background thread. 10 s timeout.
- Manual: the app's *Check for updates* command.
- The installed version is the one in `install.json`.
- The version in `latest.json` is compared as numbers (`major.minor.patch`).
  A pre-release (`0.3.0-beta.1`) is older than its release. A version that does
  not parse counts as "no update".
- **Automatic check failed** (offline, timeout, bad document): no dialog. One
  line in the diagnostics. An offline machine is not nagged at every start.
- **Manual check failed:** a dialog with the reason.

### 9.3 States and dialogs

| State | Window inside the app | Buttons |
|---|---|---|
| Available | "Version 0.2.9 is available" · "You have 0.2.8 · 85 MB" | Later · **Update** |
| Downloading | percent · "38 of 85 MB" — the app keeps working | Cancel |
| Download failed | the reason | Cancel · **Retry** |
| Ready, app in use | "Update is ready" · "Restart to switch to 0.2.9." | Next start · **Restart** |
| Ready, app in the tray | "Update is ready" · "It is installed when you quit SoundApp R from the tray." | **OK** |

- *Later*: ask again at the next start.
- *Next start*: the verified file and `ready.json` stay in `update\`. The next
  launch applies them before any window appears (§9.1).
- With "keep running in the system tray" on, closing the window does not end
  the app, so *Restart* is the only button that installs now. The dialog in the
  tray case says so instead of offering a restart that would not happen.
- Dialogs use the existing `Ui::dialog` overlay, so they match the app's theme.
- Frames: the controller reports whether it is animating; the app ORs that
  into the same term that already keeps the ticker alive for widget
  transitions. Download progress requests a redraw about 10 times a second,
  so an idle app still uses no CPU.

### 9.4 Download

- WinHTTP, opened with `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`. That is the mode
  that honours the proxy and auto-config address in Windows Settings; the
  older default mode reads only the machine-wide proxy, and Microsoft
  deprecates it
  ([`WinHttpOpen`](https://learn.microsoft.com/en-us/windows/win32/api/winhttp/nf-winhttp-winhttpopen)).
- Redirects are followed; the final status decides. A final status other than
  200 is a failure.
- `file` from `latest.json` is used only if it is a plain file name (letters,
  digits, `.` and `-`).
- The file goes to `update\<file>`; its SHA-256 is checked against
  `latest.json`; only then is `update\ready.json` written (version, tag, file
  name, checksum, install size).
- A file already in `update\` whose checksum matches is not downloaded again.

### 9.5 Restart

1. The controller checks the file's SHA-256 and the free space, then starts
   `update\<file>` as in §9.1. If the start fails, the dialog says so and the
   app stays open.
2. The app runs its own exit path — the one the tray's Quit uses, which also
   ends an app hidden in the tray.
3. From here §7.5 applies.

## 10. `nui-pack`

A bin target of `nui-shell`. Run after `cargo build --release`:

```
nui-pack --id SoundAppR --name "SoundApp R" --manifest crates\soundapp\Cargo.toml ^
         --app-dir dist\soundapp_r --setup target\release\soundapp_r_setup.exe ^
         --out dist [--tag v0.2.9]
```

- The version comes from `[package] version` of the manifest. With `--tag`,
  the tag must be `v` plus that version; otherwise `nui-pack` fails.
- `--id` is needed because the Cargo package name (`soundapp`) is not the
  install id (`SoundAppR`).
- Writes `dist\SoundAppR-0.2.9-setup.exe` and `dist\latest.json`, and prints
  the sizes and the compression ratio.
- Adds the payload-free setup program to the payload as `app\setup.exe`. It
  does this while packing and leaves `--app-dir` untouched, so nothing leaks
  into the portable zip built from that folder.
- `--algorithm xpress-huff|lzms` (default `xpress-huff`).
- Fails loudly when the setup binary already carries a payload, or when the
  version is not `major.minor.patch`.

## 11. Per-app integration — soundApp_R

| Piece | Size | Content |
|---|---|---|
| `crates/soundapp-setup/` | new crate, ~80 lines | the `SetupSpec` (§12.1) and a three-line `main` that calls `nui_shell::setup::run(&SPEC)` |
| `scripts/make-release.ps1` | edit | build the setup crate, run `nui-pack`, drop the Inno part |
| `main.rs` | ~40 lines | the hooks below |
| `config.rs` | ~10 lines | settings location (below) |

Hooks in `main.rs`:

1. Create the controller after `single_instance::claim` returned `true`.
2. An `AppEvent` variant for the controller's results, sent through the existing loop proxy.
3. Draw the controller's dialog after the app's own UI.
4. `about_to_wait`: feed the controller's events; OR its "animating" into `ui_anim`.
5. *Check for updates* in the Help window.
6. `exiting`: nothing — step 2 of §9.5 is the existing exit path.

**Settings location** (`UserConfig::path()`), shipped with M1:

| Where the exe is | Settings |
|---|---|
| installed: `install.json` is in `exe.parent().parent()`, complete or not | `%APPDATA%\SoundAppR\user.json`, always |
| build tree, or the portable zip | the current rule: `user.json` next to the exe when that folder is writable |

The gate is the receipt's presence, not its `complete` flag: an incomplete
install must not fall back into the folder that gets replaced. Custom
SoundFonts follow the settings file, as they do today.

The app's runtime logs (`perf_log.txt`, `event_log.txt`) are written beside the
exe today whenever that folder is writable. On an installed build they go
beside the settings file instead: `app\` is the installer's (D7), and a file
the app drops there would outlive updates and be reported as left over at
uninstall.

## 12. Moving soundApp_R off Inno

### 12.1 The spec

```rust
pub const SPEC: SetupSpec = SetupSpec {
    id: "SoundAppR",
    display_name: "SoundApp R",
    description: "Native audio player for FFmpeg formats, tracker modules and MIDI",
    publisher: "David Renelt",
    exe: "soundapp_r.exe",
    instance_key: Some(INSTANCE_KEY),   // the key passed to single_instance::claim
    launch_after: true,                 // start the app after an install or an update
    update: Some(UpdateSource::Github { repo: "herrbasan/soundApp_R" }),
    file_types: &[
        FileType { group: "mp3",  description: "MP3 Audio File",  icon: "mp3.ico",
                   extensions: &["mp3"] },
        FileType { group: "m4a",  description: "AAC Audio File",  icon: "m4a.ico",
                   extensions: &["m4a", "m4b", "aac", "aa"] },
        FileType { group: "flac", description: "FLAC Audio File", icon: "flac.ico",
                   extensions: &["flac"] },
        FileType { group: "ogg",  description: "Ogg Audio File",  icon: "ogg.ico",
                   extensions: &["ogg", "oga", "opus", "ogm", "mogg"] },
        FileType { group: "midi", description: "MIDI Audio File", icon: "midi.ico",
                   extensions: &["mid", "midi", "kar", "rmi"] },
        FileType { group: "mod",  description: "Tracker Module",  icon: "mod.ico",
                   extensions: &[ /* 50 */] },
        FileType { group: "pcm",  description: "Audio File",      icon: "pcm.ico",
                   extensions: &[ /* 26 */] },
    ],
    settings_dir: Some("%APPDATA%\\SoundAppR"),
    predecessor: Some(Predecessor {
        uninstall_key:
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{FF8BFF2E-7D33-44E5-BA21-1E2C06AE8C63}_is1",
    }),
    icon_png: Some(include_bytes!("../Material/soundApp_app_icon.png")),
};
```

- `SetupSpec` fields: `id`, `display_name`, `description`, `publisher`, `exe`,
  `instance_key`, `launch_after`, `update`, `file_types`, `settings_dir`,
  `predecessor`, `icon_png`. The icon is the only image the setup window draws:
  PNG bytes, decoded by `nui_shell::png` when the window opens (8-bit RGB/RGBA,
  non-interlaced — anything else is refused by name) and drawn as a circle at
  the top of the options page. Without it the page draws a themed placeholder
  tile, so an icon is never a reason to refuse an install.
- `FileType` fields: `group`, `description`, `icon` (a file name in `app\icons\`),
  `extensions` without the dot. The ProgID is `<id>.<group>`.
- `installer/file-associations.json` becomes this table and is deleted: one
  source, checked at compile time, no parser.

Conventions the fields rely on:

| Item | Rule |
|---|---|
| `settings_dir` | May start with `%APPDATA%` or `%LOCALAPPDATA%`, expanded through the known-folder API. An absolute path is used as it is. |
| `Predecessor.uninstall_key` | A path under `HKLM` (machine-wide installers). `InstallLocation` and `UninstallString` are read from it. |
| `FileType.icon` | Resolved to `<target>\app\icons\<icon>` and written as the ProgID's `DefaultIcon`. |
| `ApplicationIcon` (§8.1) | `<target>\app\<exe>,0` |
| `launch_after` | `false` only in tests: step 10 of §7.5 and the Done page then start nothing. |
| `--options <json>` (§7.2) | `{"file_types":true,"start_menu":true,"desktop":false}`; missing keys count as `false` |
| `update\ready.json` | `{"version","tag","file","sha256","install_size"}`, copied from the manifest that named the file |
| Payload-free `setup.exe` started with no arguments | Shows the wizard against its own install (§7.3): it has no payload, so it offers Uninstall or Close. |

### 12.2 First install over an old one

When the predecessor's key exists, the Options page shows a pre-ticked line:
"Remove the previous installation (installed with the old installer). Windows
will ask for permission once." On `Install`, the setup:

1. Reads `InstallLocation` from the key. If the old exe there is running, asks
   for it to be closed (as in §7.6, step 1).
2. Reads `UninstallString`, strips the quotes, and starts that program with
   `/VERYSILENT /NORESTART /SUPPRESSMSGBOXES` through `ShellExecuteEx` with the
   verb `runas`. The old uninstaller insists on administrator rights, so a
   plain `CreateProcess` would fail with `ERROR_ELEVATION_REQUIRED` without
   showing a prompt. COM is initialized on the setup's UI thread, as
   `ShellExecuteEx` requires.
3. Does not trust the exit code: the old uninstaller restarts itself from
   `%TEMP%`, elevated. It waits up to 60 s for the key to disappear.

If that is declined or fails, the new install continues and says so.

State on David's machine, read 2026-12-05: Inno entry for **0.2.7** in the
machine-wide uninstall list at `C:\Program Files\SoundApp R\`; settings
already in `%APPDATA%\SoundAppR`; no file in `Program Files\SoundApp R` that
the app wrote.

Two things the new installer cannot do:

- A taskbar pin to the old location dies with the old install and has to be
  pinned again. Windows has no supported call for pinning. The Done page says
  so when the predecessor was removed.
- The old machine-wide ProgIDs (`SoundAppR.*` under `HKLM`) belong to the old
  uninstaller. The per-user ones win wherever both exist (§8.1).

### 12.3 Release workflow

`v*` tag → workflow → `make-release.ps1` → assets:

| Asset | Change |
|---|---|
| `SoundAppR-<v>-setup.exe` | built by `nui-pack` instead of ISCC |
| `latest.json` | new |
| `SoundAppR-<v>-portable.zip` | unchanged |
| `SHA256SUMS.txt` | unchanged |

Removed: `installer/soundapp_r.iss`, `installer/associations.iss`,
`installer/Generate-Associations.ps1`, the Inno install step in the workflow.

## 13. Testing

**Unit** (`cargo test -p nui-shell`), no system changes:

- trailer write → read round trip; a flipped byte is detected; a trailer
  followed by a certificate table is still found; zero padding to a multiple
  of 8
- payload table + chunked compress → decompress round trip through `Cabinet.dll`,
  including a chunk that does not compress
- path validation: `..`, drive letters, leading `/` are rejected
- version compare: equal, newer, older, pre-release, junk
- `latest.json` and `install.json` reading and writing, with commas, quotes
  and non-ASCII in paths
- target validation rules
- the pending-receipt rule: promote only when `app\` exists and `app.new\` does not

**Integration** (`NUI_SETUP_ITEST=1 cargo test -p nui-shell -- --ignored`). A
throwaway spec: id `NuiSetupSelfTest`, no `predecessor`, no `instance_key`, a
`settings_dir` inside the temp folder, `launch_after: false`. Nothing touches a
real app. The elevated-refusal test runs only on a runner that is not elevated,
and is reported skipped otherwise.

- install → assert keys, shortcuts, Apps entry, files → uninstall → assert all gone
- update 1.0.0 → 1.1.0: the new version runs, the receipt names it
- a file the user dropped into `app\` is gone after the update (D7)
- apply with a `pid` that never exits: exit code 2, the old version intact
- apply with a damaged payload: exit code 3, the old version intact, no
  `ready.json` left
- a second setup instance while one runs: refused
- `--crash-after <n>` for every step of §7.4 and §7.5, including 7a and 7b
  separately: the state on disk is one of §6.2, and the named recovery
  reaches its end state — "not installed" for §7.4, "installed" with the
  right version for §7.5
- uninstall leaves a file the receipt does not list, and reports it
- uninstall leaves no `app\` folder and no `<target>` when nothing else is in
  them; the `%TEMP%` copy is gone after the next setup runs

**Visual**: `setup.exe --screenshot --page options|progress|done|error|update|uninstall`, cloaked, as nui-demo does.

**End to end**, on this machine, at the end of each milestone (§14).

## 14. Milestones

Each ends in something that can be run and judged.

| # | Scope | Done when |
|---|---|---|
| M1 | Install and uninstall. `setup`, `registration`, `payload`, `nui-pack`, `json`, `hash`; the `soundapp-setup` crate; the settings location. | `.\scripts\make-release.ps1` produces the setup file locally. Running it installs to `%LOCALAPPDATA%\Programs\SoundApp R` with no admin prompt. The Start-menu shortcut starts the player, and its settings are in `%APPDATA%\SoundAppR`. *Open with* on an `.mp3` lists SoundApp R with its icon; the Default apps page lists it. Windows › Apps lists "SoundApp R 0.2.9", and its Uninstall works. A file left in `app\` survives uninstall and is reported. Every `--crash-after` case of §7.4 recovers. |
| M2 | Update. `update`; the six hooks; the release workflow builds the setup file and `latest.json`. | The old Inno version is uninstalled by hand. Install from a GitHub release. Publish a newer release. Start the app: the dialog appears, *Update* downloads, *Restart* lands on the new version with the same file open; Apps shows it; a taskbar pin still works. Every `--crash-after` case of §7.5 recovers. SmartScreen and Defender behaviour on the app-started setup is recorded (R1, R2). |
| M3 | Retire Inno. Predecessor removal; delete the Inno files; docs. | On a machine with the old install, the new setup removes it, with one admin prompt, and leaves one Apps entry. No Inno file is left in the repo. `Agents.md`, `README.md` and a handover are current. |

## 15. Risks and things not yet verified

| # | Risk | When |
|---|---|---|
| R1 | Windows SmartScreen may warn about a downloaded setup file with no signature. | Verify at M2. A signing certificate costs money — a decision for later. The package format allows signing after packing (§5.1). |
| R2 | An antivirus may object to the app starting a freshly downloaded self-extracting exe, or to an uninstaller that moves itself to `%TEMP%`. | Verify at M2 and M1. |
| R3 | A file in `app\` may stay open (Explorer reading an icon, an antivirus scan) during the rename. | 10 s retry window (§7.5). Measure at M2. |
| R4 | The compression ratio may be worse than Inno's LZMA (85 MB for 118 MB). | Measure at M1 with both algorithms. |
| R5 | The Inno uninstaller's behavior when started non-elevated with the `runas` verb: the prompt, the wait, the result on decline. | M3. |
| R6 | Whether every shell surface agrees that the per-user ProgIDs win over the old machine-wide ones. | M3. |
| R7 | Moving a running `setup.exe` into `%TEMP%` (the uninstall's last stage). The moved copy stays there until the next setup run removes it. | M1. |
| R8 | A file the user opens during an update is lost, because the launch forwards to nobody. | Accepted; the window says an update is being installed. |
| R9 | The setup UI is mouse-driven: nui has no keyboard focus order yet. `Esc` cancels. | Known gap of the toolkit. |
| R10 | An update published between a check and a download cannot break the download (tag-pinned URL), but the manifest read can be one release behind. | Accepted. |
| R11 | Windows' *Default apps* page may take a moment to list a newly registered app. | M1. |

## Appendix — setup UI

Colors are the slate theme. The setup window follows the Windows app theme
(`AppsUseLightTheme`), since it has no settings of its own.

Options page, about 560 × 420:

```
┌──────────────────────────────────────────────────────────────┐
│ ■  Install SoundApp R              ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄   —  ✕ │  nui chrome: header only
├──────────────────────────────────────────────────────────────┤
│  ♪  SoundApp R 0.2.9                                         │
│     New installation · 118 MB                                │
│                                                              │
│  INSTALL LOCATION                                           │
│  ┌────────────────────────────────────────┐  ┌──────────┐   │
│  │ C:\Users\dave\AppData\Local\Programs\… │  │ Browse…  │   │
│  └────────────────────────────────────────┘  └──────────┘   │
│  No admin rights needed for this folder                     │
│                                                              │
│  OPTIONS                                                     │
│  [x] Register SoundApp R for its file types                  │
│  [x] Start menu shortcut                                     │
│  [ ] Desktop shortcut                                        │
│  [x] Remove the previous installation (old installer)        │
│      Windows will ask for permission once                    │
├──────────────────────────────────────────────────────────────┤
│                                             Cancel    Install │
└──────────────────────────────────────────────────────────────┘
```

- Chrome: `ChromeSpec { title, minimize: true, close: true, .. }` with menu,
  maximize, sidebar and status off.
- Progress page: "Installing SoundApp R 0.2.9", a percent, and the steps
  *Extract files · Register file types · Create shortcuts · Register in
  Windows*, each marked done, current or pending.
- Done page: "SoundApp R 0.2.9 is installed". When file types were
  registered: "Windows only lets you pick the default player." and a link
  *Open Default apps* (`ms-settings:defaultapps`). When the predecessor was
  removed: "Pin SoundApp R to the taskbar again if you had it there." Then
  "[x] Start SoundApp R now" and *Finish*.
- Error page: what failed, which state the machine is in ("Nothing was
  changed." / "SoundApp R 0.2.8 is unchanged."), the log path, *Close*.
- Update window, about 480 × 200: "Waiting for SoundApp R to close…" →
  "Installing 0.2.9" with a percent → closes when the app starts.
- Uninstall: the confirmation of §7.6, then the steps *Close the running app ·
  Remove file types and shortcuts · Remove files*.

Widget ids: the chrome owns `1..=5`; setup widgets start at `100`.
