# Handover — migrate nui-demo onto nui_shell::app_window + Chrome

> **Status: COMPLETE (2026-12-02).**
> - Phase A + Phase B option A landed in `f27319f` (`PrimaryReveal`, `create_primary`, `WindowEvent::Focused`, `surface_colors`).
> - Phase C landed: `ChromeSpec::actions: Vec<ChromeAction>` + `ChromeFrame::action_clicked` + title clipping in `nui_shell::chrome`; `nui-demo`'s hand-drawn header and drag-zone check collapsed into real `Chrome` (menu · title · inspector/settings actions · theme toggle · min/max/close). Menu bar (`ui.menu_bar`) and FPS badge (status dialog) were never in the header, so no menu-items/badge Chrome API was needed.

Goal: nui-demo stops hand-rolling its primary window and becomes the second
consumer of the app-window/Chrome consolidation (n000b is the first). This
also delivers the focus shades and theme toggle to the demo for free.

## Current state (facts, verified 2026-12-01)

nui-demo (`crates/nui-demo/src/main.rs`, ~2.8k lines) uses nui_shell only for
low-level window primitives:

- `WindowManager`, `WindowSpec` — secondary windows (line 256, 2057)
- `update_resize_cursor`, `try_start_window_resize`, `drag_window_live` —
  resize/drag (2096, 2117, 2457, 2489)

Hand-rolled in `App::resumed` (~2361-2399):

- `Window::default_attributes()` + title "NUI Rust — Component Playground",
  1220×740, min 900×600, `.with_decorations(false)`, Windows extras:
  `with_undecorated_shadow(true)`, `CornerPreference::Round`,
  `border_color 55,55,55`
- `Renderer::new(event_loop, attrs, prefer_backend, theme_base)` directly
- reveal branch: `renderer.request_reveal()` normally, `renderer.cloak_and_hide()`
  when `cloaked_capture` (screenshot mode — window must never map/focus)
- NO `install_taskbar_group` call, NO `Focused` event handling

The demo draws its own header (~line 480): `theme.header_height()` 3.25rem,
2rem icon buttons "matching the web Playground header exactly", menu bar with
zoom items (0.80/1.00/1.25/1.50, ~line 598), FPS/IDLE badge (~2695), plus a
collapsible sidebar it manages itself. `secondary_window_header` (~2203)
draws managed windows' headers via a Ui helper.

## What nui_shell offers (post 2026-12-01 session)

- `AppWindowSpec` + `create_primary` (nui-shell/src/app_window.rs): spec →
  `WindowManager::build_window_attrs` → `Renderer::new` → `request_reveal` →
  `install_taskbar_group` → `Chrome::new(spec.chrome)`. `build_window_attrs`
  already applies the identical shadow/corner/border extras the demo
  hand-rolls (window.rs ~880-906) — attribute parity is proven.
- `Chrome`/`ChromeSpec` (chrome.rs): header (menu/title/caption buttons with
  focus dimming), `ChromeState::focused` background shades (dark: shade2→
  shade1 focused; light: gray 210 unfocused / gray 128 + white foreground
  focused), `theme_toggle` (static half-filled sun, `ICON_CONTRAST` U+E900 —
  injected into the icon font, same glyph as the web sprite's `brightness`),
  `ChromeFrame` outcomes incl. `theme_toggled`, `content_rect_px` geometry.
- `PaneEdgeOverlay` — NOT needed by the demo: it has no child-HWND pane, its
  pages draw on the parent surface and the manual resize path already works.

## Migration plan

### Phase A — window path (mechanical, do first)

1. Add a reveal knob to `create_primary` (required — the cloak branch must
   cancel the pending reveal BEFORE any present, and `create_primary` currently
   unconditionally calls `request_reveal`):
   ```rust
   pub enum PrimaryReveal { Immediate, Cloaked }
   pub fn create_primary(event_loop, spec, theme_base, reveal: PrimaryReveal) -> PrimaryWindow
   ```
   `Cloaked` → `renderer.cloak_and_hide()` instead of `request_reveal`.
   Migrate n000b (nWorkspace, crates/n000b/src/main.rs) to the new signature
   in the same commit — it is the only other consumer.
2. In nui-demo `resumed`: replace the hand-rolled block with
   `create_primary(event_loop, &spec, Some(theme_base), reveal)` where
   `reveal = if cloaked_capture { Cloaked } else { Immediate }`. Keep
   `AppWindowSpec { window: WindowSpec { key: "primary", title: "NUI Rust —
   Component Playground", width: 1220, height: 740, min_width: 900,
   min_height: 600, undecorated: true }, ... }`.
3. Delete the now-dead attribute block. Verify: normal run maps+focuses as
   before; screenshot run (`--screenshot` path, `cloaked_capture`) stays
   unmapped — this is the regression to watch.

### Phase B — Chrome adoption (the actual consolidation)

4. Wire `ChromeState`: set `chrome.state.focused` from a new
   `WindowEvent::Focused` handler (demo has none today); set
   `chrome.state.maximized` if the demo ever maximizes.
5. Theme toggle: demo already owns `dark_mode` — enable
   `ChromeSpec::theme_toggle`, flip `dark_mode` on `frame.theme_toggled`,
   rebuild `Theme::dark/light(ui_zoom)` (demo passes `ui_zoom` as rem — keep
   that). The focus shades then work with zero extra code.
6. The DECISION of this migration: the demo's custom header is
   web-playground-parity (menu bar + zoom menu + FPS badge) and richer than
   `ChromeSpec`. Two options:
   - A (recommended first step): keep the demo's custom header, construct
     `ChromeSpec { menu: false, title: None, minimize: false, maximize: false,
     close: false, sidebar: false, status: false, .. }` so Chrome draws
     nothing and serves as pure geometry (`content_rect_px`) + hit-test until
     the header migrates. The toggle then moves into the demo's own header
     row initially (or lands with Phase C).
   - B (follow-up, own session): extend `ChromeSpec` with a menu-items API
     (entries with optional submenu, checked state — the zoom menu is the
     driving case) and a badge slot (FPS/IDLE). Then the demo header becomes
     framework chrome and Phase A's noop-Chrome collapses into the real one.

### Verify checklist (end state)

- Normal launch: window maps focused, undecorated shadow + round corners +
  55-gray border identical to today; taskbar button groups secondary windows
  (install_taskbar_group now runs via create_primary — confirm grouping
  didn't break).
- Screenshot/cloaked mode: no map, no focus, output identical.
- Resize all edges/corners + live drag still work (manual path — no overlay).
- Focused/unfocused: header steps a shade (dark 40→30, light 210→128 with
  white text) — pixel-check one strip if in doubt (GetPixel instrument
  pattern: see memory #7550; DPI-unaware processes lie, sample app-side).
- Theme toggle: whole demo flips including header, zero renderer changes.

## Repo states at handover time

- nUI_rust master `77862ec` — pane-seam fix + focus shades + theme toggle +
  ICON_CONTRAST font injection (clean tree).
- nWorkspace master `d8acf1b` + `c54fed2` — n000b consumes all of it
  (clean tree).
- Memory: #7551 (icon divergence + font-injection recipe), #7550
  (WindowFromPoint/pixel instrument), #7548 (seam fix state).
