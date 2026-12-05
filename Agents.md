# nUI_rust — LLM briefing

Native Rust UI toolkit. Four crates:

- **`crates/nui-anim`** — zero-dependency, host-clocked general-purpose animation engine
  (`AnimEngine`, `Timeline`, `Tween`, `Ease` catalog + exact `CubicBezier`, typed
  generation-checked `Channel<T>`, single-owner invariant, declarative `toward`, lifecycle events).
  Re-exported by `nui` as `nui::anim`.
- **`crates/nui`** — the library. **Zero** application or audio dependencies (depends on `nui-anim`).
  Keep it general-purpose so it stays extractable.
- **`crates/nui-shell`** — the native app runtime on top of nui: `WindowManager`/`WindowSpec`,
  tray, taskbar grouping, drag/resize, focus helpers, `single_instance` (Windows-only for now,
  keyed by caller-supplied instance id, opaque string messages), and **`FrameTicker`**
  (`src/frame_ticker.rs`): one background thread that wakes the host per frame, either locked to
  the DWM composition cycle via `DwmFlush()` (adapts to 60/120/144/240 Hz on GPU *and* CPU
  backends, falls back to a 60 Hz high-resolution waitable timer and re-probes DWM when it fails)
  or at a `FixedFps` cadence. Unacked ticks coalesce, and an inactive ticker is fully parked on a
  condvar — zero idle CPU. `set_pacing` swaps the cadence in place while active *or* parked, so a
  host can drop from compositor rate to a base playback rate and back without restarting the
  thread (adopted by `soundApp_R`, which owns the ticker and switches between `Vsync`/`--fps` high
  rate and a 66 ms base rate). Owns `src/window.rs`. `nui::diag::diag` is `pub` so the shell can
  write host lifecycle diagnostics.
- **`crates/nui-demo`** — component playground. Depends only on `nui` + `nui-shell` + `winit`. Never on app code.
  This is the iteration surface for design work: `cargo run -p nui-demo --release`.

## Where things live (`crates/nui/src/`)

| File | Contents |
|---|---|
| `render.rs` | Dual backend — GPU instanced OpenGL 3.3 SDF and CPU `softbuffer` blitter with a static-layer cache. Primitive `kind = 0..6`: 0 sharp rect, 1 Swash glyph, 2 Fontdue glyph, 3 SDF shadow, 4 AA capsule line, 5 RGBA image quad, 6 premultiplied cached surface (`cacheAsBitmap`). Everything carries a per-instance `clip_rect`. Composable `GroupState` stack (`push_group`/`pop_group`: opacity + offset, suspended during overlays, clips inside groups translate). Cached surfaces: `Scene::create_surface`/`update_surface`/`release_surface`/`surface_quad` with `SurfaceId` handles, baked by `rasterize_surface_pm` (exact Porter-Duff source-over into premultiplied RGBA8); they persist across `clear_all`/`clear_dynamic` and the GPU backend batches texture runs so the no-surface path stays a single draw call. Zero-flash window reveal via `DWMWA_CLOAK` + first-fill brush; windows are created hidden and uncloaked after the first presented frame. |
| `text.rs` | Swash OpenType shaping (`kern`/`liga`), Skrifa hinting, 4-bin horizontal subpixel positioning, linear-light gamma LUT, `2048x2048` glyph atlas, shaped-run caching, `layout_rotated_ccw45`. Never clear the atlas mid-frame — `prepare_frame()` flushes at frame start. |
| `widgets.rs` | `nui_wc2` v3.0.0 "slate" theme tokens, `UiState` (owns `nui_anim::AnimEngine`, lag-smoothed `dt`, frame-boundary `anim_events`, `frozen_surfaces` cache), interactive widgets (`Ui::anim_toward`/`anim_set`/`anim_value`/`push_group`/`pop_group`), explicit `cacheAsBitmap` (`Ui::capture_surface`/`freeze_surface`/`draw_frozen_surface`/`thaw_surface` — bake once into a `SurfaceId`, re-bake only on size/theme change, free the bitmap when settled), `Ui::dialog` (bitmap-cached open/close transition: one fading/scaling surface instead of per-primitive fades; live interactive at rest), `virtual_list`, waveform, polyline, Win32 clipboard, dropzone. |
| `layout.rs` | Declarative layout engine — `Length`, `cols`/`rows`, `layout_grid`, cards, input groups, form fields. |
| `window.rs` | **Moved to `crates/nui-shell/src/window.rs` (2026-11-29).** Multi-window manager (`WindowManager`, `ManagedWindow`, shared text-atlas sync, tray icon, taskbar grouping, fast OS focus). |
| `diag.rs` | Diagnostics scaffolding. |

## Rules

- Dark mode by default (`Theme::dark(rem)`); light mode stays supported and toggleable.
- Zero idle CPU: `ControlFlow::Wait` when static; frames come from `nui_shell::FrameTicker`
  (`set_pacing` + `set_active` in `about_to_wait`), never from a `WaitUntil(now + 16ms)` timer.
  Ack a tick only after its frame work: an early ack re-queues the next tick while the frame
  renders, so winit's queue never empties and `about_to_wait` (quit check, ticker activation)
  stops running.
- Startup latency is a feature: FFmpeg-free here, but the first frame must still never flash
  (hidden-create → first present → uncloak).
- **Frameless windows ride winit's undecorated path — never style surgery.** Keep the native
  style bits (`WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU`);
  winit suppresses the frame visually via its `WM_NCCALCSIZE` client-area override (the same
  stack Tauri/tao ship). History (2026-10 → removed 2026-11-30, found via n000b): manually
  stripping the bits caused (a) a taskbar-restore bounce (swallowing `WM_NCACTIVATE` in an NC
  guard starved winit of every `Focused` event, so the shell's restore+activate failed into an
  instant re-minimize), (b) degraded snap/alt-tab/unmaximize. The original motivation for the
  strip — a surface-placement offset on Intel HD 520 + Parsec @144 DPI (content at frame
  origin, dy=+45 dx=+11) — was measured on winit of that date; if it ever reappears, compensate
  in the render surface (frame-origin offset), NOT in style bits.

## Direction (agreed 2026-11-29)

- **One repo, public layers.** `nui` is a public, independently adoptable UI toolkit — not a private
  layer of an app framework. **`nui-shell`** (landed 2026-11-29, also public and optional) owns:
  multi-window registry, hidden-create/uncloak reveal, native drag/resize + DWM frame-offset
  correction, tray, taskbar grouping, single instance (generic keyed hand-off, app interprets
  messages). The winit event loop still lives in each app binary for now.
  **Installer, updater, uninstaller** (agreed 2026-12-05, not implemented): also `nui-shell`
  territory — `setup` (wizard with nui chrome, install, update apply, uninstall), `update`
  (app-side check/download/dialogs), `registration` (registry, shortcuts, Apps entry) and the
  `nui-pack` build command. An app declares itself with one compiled-in `SetupSpec`; app code
  never writes the registry. Spec: `docs/spec-setup.md`. `soundApp_R` is the first consumer and
  drops Inno Setup with it.
- **Consumers:** `soundApp_R` (first; path dep `../../../nUI_rust/crates/nui`, CI pins via the
  `NUI_RUST_REF` repo variable), then **nDeck** (microservice runner — the forcing second consumer)
  and later a Rust nPM port. Generalize only what two consumers actually require.
- **Wedge:** Windows-grade desktop apps without a WebView — polished text, dependable GPU/CPU
  rendering (RDP/no-GPU), correct native window behavior, operational shell integration.
  Not "another immediate-mode toolkit".
- **Known gaps for general duty:** no IME, no focus/keyboard navigation beyond the demo, winit event
  dispatch still lives in the soundapp binary and should become a neutral `nui::input` layer.
  The `waveform` widget is audio-shaped; generalize or leave to apps.
- **Traps to avoid:** premature cross-platform abstraction, plugin systems, egui/Slint
  feature-checklist racing, recreating soundApp policy in the shell.

## Component detail

- **`nui`** — `render.rs` with `kind = 0..6` (0 sharp rect, 1 Swash glyph, 2 Fontdue glyph,
  3 SDF shadow, 4 AA capsule line, 5 RGBA image quad, **6 cached surface**), zero-flash reveal (`DWMWA_CLOAK (13)` +
  theme-colored `GCLP_HBRBACKGROUND` brush and first fill; windows are created **hidden** and only
  uncloaked after the first presented frame), Swash subpixel shaping, `layout_rotated_ccw45` for
  atlas-cached `-45°` text, `cacheAsBitmap` surfaces (`rasterize_surface_pm` bake → `SurfaceId`
  quad at any scale/opacity), widgets, layout, window manager.
- **`nui-demo`** → **`nui_demo.exe`** — 6-tab NUI Component Playground (*Controls & Inputs*,
  *Layout & Cards*, *Vectors & Canvas*, *Typography & Icons*, *Virtual List 10k*, *Menus & Overlays*)
  in a real app shell: undecorated header (empty middle = live drag zone), menu bar, animated
  collapsible sidebar, right-click context menu, modal dialog, and a tab-switch entrance
  (opacity + upward slide via one `push_group`, skipped on the first frame/`--screenshot`). Plus a secondary `UiState` Inspector
  window (`W`) and dropzone preview (`D`); resizable via edge/corner hit-testing. Primary window
  comes from `nui_shell::create_primary` (noop `ChromeSpec` — the demo's custom header carries
  focus shades via `Chrome::surface_colors`/`ghost_icon` until it migrates into real chrome).
  Supports
  `--screenshot <path.png>` for visual verification. **The iteration surface for nui design work.**
  A `--screenshot` run is fully cloaked: every window stays hidden and `DWMWA_CLOAK`ed, no
  reveal/focus call is made, and the capture frames come from the loop tick (a hidden window is
  never sent `WM_PAINT`), so captures are safe while the machine is in use.

## Artifacts you can look at

Build output that is meant to be *seen* goes to `dist\` at the repo root - never
`target\`, which `cargo clean` wipes and which nobody finds by hand.
`scripts\preview.ps1` regenerates all of it in one run: `dist\preview\*.png` for
each setup page and `dist\setup-demo.exe`, a runnable installer window (its payload
is a stub - look at it, do not press INSTALL). `/dist` is gitignored.

## Docs

- `docs/spec-animation-engine.md` — `nui-anim` specification (implemented 2026-12-02).
- `docs/spec-setup.md` — installer / updater / uninstaller specification (`nui_shell::setup`).
  **Milestones 1 and 2 implemented 2026-12-05**: install and uninstall (§7.4, §7.6)
  and the update flow (§7.5, §9) live in `nui-shell` (`hash`, `json`, `registration`,
  `setup::{spec,payload,install,ui}`, `update::{http,mod}`, `bin/nui-pack`) and are
  consumed by `soundApp_R`'s `crates/soundapp-setup` (spec + setup binary) and
  `soundapp` (the updater). Still specification only: the Inno predecessor removal
  (§12.2) and M3's cleanup.
- `docs/handover-animation-engine.md` — architecture, load-bearing gotchas, and next-session candidates for `nui-anim`, `FrameTicker`, and `cacheAsBitmap` (`kind = 6`).
- `docs/handover-nui-demo-migration.md` — `nui-demo` chrome migration notes.

## Origin

Extracted 2026-11-29 from `herrbasan/soundApp_R` with `git subtree split`, so per-crate history
is intact. The hard-won Win32/DWM findings (frameless composition offset, lost-first-paint,
window-toggle and modifier-state traps) are written up in that repo's
`docs/handover_*.md` and `docs/window-toggle-diagnostics.md` — read them before touching
anything non-client or focus related.
