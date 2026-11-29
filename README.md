# nUI_rust

A native Rust UI toolkit. Two crates:

- **`nui`** — the UI library. Dual-backend renderer (GPU OpenGL 3.3 instanced SDF, and a CPU
  `softbuffer` pixel fallback), swash-based browser-grade typography, `nui_wc2` v3.0.0 "slate"
  widgets, and a declarative layout engine. No audio, no application code — general purpose.
- **`nui-demo`** — the component playground. Six tabs of live controls, layout, canvas, typography,
  virtual list and overlays, inside a real app shell (menu bar, collapsible sidebar, context menu,
  dialog). Run it with:

  ```
  cargo run -p nui-demo --release
  ```

Windows-first: the rendering and window code path is built and tested on Windows (Win32 + DWM).
Dark mode is the default everywhere.

## Status

Extracted from [`soundApp_R`](https://github.com/herrbasan/soundApp_R), where `nui` was developed
alongside a real player application. Git history for both crates is preserved.

Planned next: an app-shell crate (`nui-shell`) carrying window management, tray icon, taskbar
grouping, single-instance hand-off and installer helpers — currently still inside `nui/src/window.rs`.
