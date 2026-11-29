# nUI_rust — LLM briefing

Native Rust UI toolkit. Two crates:

- **`crates/nui`** — the library. **Zero** application or audio dependencies. Keep it
  general-purpose so it stays extractable.
- **`crates/nui-demo`** — component playground. Depends only on `nui` + `winit`. Never on app code.
  This is the iteration surface for design work: `cargo run -p nui-demo --release`.

## Where things live (`crates/nui/src/`)

| File | Contents |
|---|---|
| `render.rs` | Dual backend — GPU instanced OpenGL 3.3 SDF and CPU `softbuffer` blitter with a static-layer cache. Primitive `kind = 0..5`: 0 sharp rect, 1 Swash glyph, 2 Fontdue glyph, 3 SDF shadow, 4 AA capsule line, 5 RGBA image quad. Everything carries a per-instance `clip_rect`. Zero-flash window reveal via `DWMWA_CLOAK` + first-fill brush; windows are created hidden and uncloaked after the first presented frame. |
| `text.rs` | Swash OpenType shaping (`kern`/`liga`), Skrifa hinting, 4-bin horizontal subpixel positioning, linear-light gamma LUT, `2048x2048` glyph atlas, shaped-run caching, `layout_rotated_ccw45`. Never clear the atlas mid-frame — `prepare_frame()` flushes at frame start. |
| `widgets.rs` | `nui_wc2` v3.0.0 "slate" theme tokens, interactive widgets, `virtual_list`, waveform, polyline, Win32 clipboard, dropzone. |
| `layout.rs` | Declarative layout engine — `Length`, `cols`/`rows`, `layout_grid`, cards, input groups, form fields. |
| `window.rs` | Multi-window manager (`WindowManager`, `ManagedWindow`, shared text-atlas sync, tray icon, taskbar grouping, fast OS focus). **Destined for a future `nui-shell` crate** — window management, tray, taskbar, single-instance and installer helpers live here for now. |
| `diag.rs` | Diagnostics scaffolding. |

## Rules

- Dark mode by default (`Theme::dark(rem)`); light mode stays supported and toggleable.
- Zero idle CPU: `ControlFlow::Wait` when static, and gate `request_redraw()` on `next_frame`
  inside `about_to_wait` — never call it unconditionally.
- Startup latency is a feature: FFmpeg-free here, but the first frame must still never flash
  (hidden-create → first present → uncloak).

## Origin

Extracted 2026-11-29 from `herrbasan/soundApp_R` with `git subtree split`, so per-crate history
is intact. The hard-won Win32/DWM findings (frameless composition offset, lost-first-paint,
window-toggle and modifier-state traps) are written up in that repo's
`docs/handover_*.md` and `docs/window-toggle-diagnostics.md` — read them before touching
anything non-client or focus related.
