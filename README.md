# nUI_rust

A native Rust UI toolkit. Three crates:

- **`nui`** — the UI library. Dual-backend renderer (GPU OpenGL 3.3 instanced SDF, and a CPU
  `softbuffer` pixel fallback), swash-based browser-grade typography, `nui_wc2` v3.0.0 "slate"
  widgets, and a declarative layout engine. No audio, no application code — general purpose.
- **`nui-shell`** — the native application runtime, built on `nui`. Multi-window manager
  (`WindowManager`/`WindowSpec`), zero-flash hidden-create/uncloak reveal, undecorated live
  drag/resize with edge hit-testing, tray icon, taskbar group minimize/restore, focus helpers,
  and single-instance hand-off (`single_instance`, keyed by a caller-supplied instance id;
  messages are opaque strings the application interprets). Optional: adopt `nui` without it.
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
alongside a real player application. Git history for both crates is preserved (use
`git log --follow -- <file>` across the reparent commit).

2026-11-29: `nui-shell` exists and is in use — the player consumes the window manager, tray,
taskbar and single-instance hand-off through it, with byte-identical rendering before/after.
Still to come: file-association/installer helper templates, and a second consumer app (nDeck)
to harden the public API.
