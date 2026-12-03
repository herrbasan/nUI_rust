# Handover — `nui-anim`, `FrameTicker`, and `cacheAsBitmap` (`kind = 6`)

Date: 2026-12-02
Repo: `herrbasan/nUI_rust` (`master`)
Last pushed commit: `ee4a809` (`nui-anim engine, Scene groups, widget migration, and DWM FrameTicker`)
Uncommitted working tree on top of `ee4a809`: `cacheAsBitmap` (`kind = 6` cached surfaces + `Ui` freeze/thaw API + `Ui::dialog` bitmap transitions) + Step 4 (`nui-demo` tab panel entrance) + docs.

## 0. 2026-12-03 update — `soundApp_R` adoption

- The uncommitted pass above was verified and pushed as `9d1d5b7`.
- `FrameTicker::set_pacing` now changes cadence in place. `soundApp_R` owns a ticker and receives `AppEvent::FrameTick`: base playback uses `FixedFps(1000 / 66)`, while loads, transitions, drags, and Monitoring/Mixer use compositor `Vsync` (or explicit `--fps`). The event loop itself only uses `Wait` / `WaitUntil(quit)`.
- The app-owned cover crossfade now uses a reserved `nui::anim` channel (`power2().out()`, 0.2 s) instead of its own `Instant` + easing function.
- **Win32 fixed-rate gotcha:** use `SetWaitableTimer`, exactly as winit does, with `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`. `SetWaitableTimerEx` passed isolated unit tests but crashed after ~3 s when sustained ticking ran beside a winit event loop in release builds. Replacing it with the non-Ex setter fixed both `nui-demo --animate --fps 60` and `soundApp_R` active playback.
- Verification: nUI workspace **127 passing**; `nui-shell` release tests **16 passing**; soundApp **109 passing / 13 ignored / 1 pre-existing audio-latency failure** (`tape_param_change_latency_real_pipeline`). Cloaked static screenshot is byte-identical to the pre-migration baseline; active playback runs five seconds at ~15 fps with zero reported slow frames.

## 1. What landed

### Pushed in `ee4a809`
1. **`crates/nui-anim`** (zero dependencies, re-exported by `nui` as `nui::anim`):
   - `AnimEngine` (host-clocked `tick(dt) -> effective_dt`, lag smoothing default `0.5s -> 1/60s`, global `time_scale`, `is_active`, `drain_events`).
   - Value store: `AnimValue` (`Num`, `Vec2..4`, linear-light `Rgba`), `Animatable`, typed `Prop<T>`, generation-checked `Channel<T>` / `ChannelIndex` (`PartialEq` across both), idempotent interning, `release` / `release_object`.
   - `Timeline` / `Tween` / `TweenBuilder`: position parameters (`Start`, `End`, `Absolute`, `After`, `Label`, `LabelAfter`, `PreviousStart/End` + offsets), `Repeat` (`count`, `repeat_delay`, `yoyo`), `play`/`pause`/`reverse`/`seek`/`set_time_scale`/`kill`/`kill_object`/`clear`, exact end-value writes, single-owner invariant with same-timeline `pending_kills` sweep, `auto_remove_children` on root timeline.
   - `Ease` catalog (`src/ease.rs`): `none`/`linear`, `power1..power4` (polynomial degree `2..=5` = quad..quint), `expo`, `circ`, `sine`, `back`, `elastic` (continuous phase for `amplitude > 1`), `bounce`, `steps(n)`, exact Newton-Raphson+bisection `cubic_bezier(x1,y1,x2,y2)`, `custom(fn(f32)->f32)`. **No third-party brand names in code.**
   - 69 unit tests + 1 doc-test.
2. **`Scene` groups + backend alpha fixes (`crates/nui/src/render.rs`)**:
   - `GroupState { opacity, dx, dy }`, composable `push_group`/`pop_group`, suspended during `begin_overlay()`, inner `push_clip` shifted by `(dx, dy)`, `kind = 4` capsule endpoints translated in `border_color`.
   - Backend fixes: CPU glyph path (`kind = 1, 2`) multiplies coverage by instance alpha; `kind = 5` image quad multiplies alpha by `fill_color[3]` on both GPU and CPU.
   - `rasterize_cpu` + `Renderer::new_gpu` + `Renderer::render_to_rgba`.
   - 11 structural + CPU/GPU pixel tests in `crates/nui/tests/scene_groups.rs`.
3. **Widget migration (`crates/nui/src/widgets.rs`, `crates/nui-demo/src/main.rs`)**:
   - `UiState` owns `anim: AnimEngine` and frame-boundary `anim_events` (drained in `end_frame`, cleared in `begin_frame`); `begin_frame` passes raw `dt` to `anim.tick(raw_dt)` (dropped the old `0.05` clamp).
   - Removed `animate_bool`, `animate_f32`, `flash_alpha`, `ease_*`, pull vecs, and all XOR animation keys; replaced with typed `anim_props::*`.
   - Motion rules (David's preference):
     - On-screen throughout (`props_toward` / `props_bool`, tabs, indicator, switches, sidebar, chevron, hover): `Ease::power4().in_out()`.
     - Enter/exit transparency (`props_fade`: `select`, `menu`, `dialog`): open = `Ease::power4().out()`, close = `Ease::power2().ease_in()` over `(open_dur * 0.65).min(0.22)` (`power4.ease_in` holds at ~97% for half the duration and feels stalled).
     - Press flash (`props_flash`): instant `anim_set(1.0)` on `held || clicked` + immediate `0.10 s` `Ease::power3().out()` fade scheduled on `clicked` so `is_active()` wakes the loop.
   - Fixed `select` popup height-mask chop/jitter (now full-height fade + rigid `4 px` slide matching `menu`, faded scrollbar track) and fixed late-close stalls (`animating = true` on `select` click, outside click in `end_frame`, `menu` click, `dialog` Escape).
4. **DWM-synced global render loop (`crates/nui-shell/src/frame_ticker.rs`)**:
   - `FrameTicker` + `FramePacing::{Vsync, FixedFps(f64)}`: background thread parked on `Condvar` (**0.00 s** idle CPU), `DwmFlush()` vsync by default (auto-adapts to 60/120/144/240 Hz; `dwm_refresh_hz()` live-verified `60.00 Hz` with `cbSize = 292`), high-res Win32 `CreateWaitableTimerExW`/`SetWaitableTimerEx` for `FixedFps` (avoids 15.625 ms Windows timer quantization), `DwmFlush` failure logs once via `nui::diag` and falls back to 60 Hz high-res timer with 2 s re-probe.
   - Wired `nui-demo` onto `EventLoop::<DemoEvent>::with_user_event()` + `DemoEvent::VsyncTick` + `ControlFlow::Wait`.
   - 9 unit tests in `frame_ticker.rs`.

### Uncommitted on top of `ee4a809` (ready to commit & push)
5. **Flash-style `cacheAsBitmap` cached surfaces (`kind = 6`)**:
   - `crates/nui/src/render.rs`: generation-checked `SurfaceId`, persistent `Scene` surface slots (survive `clear_all`/`clear_dynamic`), `create_surface`/`update_surface`/`release_surface`/`is_surface_live`/`surface_size`/`surface_quad`.
   - `rasterize_surface_pm`: premultiplied RGBA8 offscreen rasterizer (Porter-Duff `source-over`; Swash over `dst_a == 255` uses `gamma.blend_linear` for bit-identical text).
   - `kind = 6` premultiplied surface quad on both CPU (clamped-edge bilinear) and GPU (`GL_LINEAR` + `GL_CLAMP_TO_EDGE`, per-slot GL texture sync with deletion on release, batched texture-run draw path preserving single `draw_arrays_instanced` fast path when no `kind = 6` present).
   - 7 CPU + GPU pixel tests in `crates/nui/tests/cached_surfaces.rs` (zero-bleed atomic opacity, `0.5x`/`1.0x`/`1.5x` scaling with Swash ink + shadow, persistence, `update_surface`, stale `SurfaceId` panics).
6. **Explicit `Ui` freeze/thaw API + `Ui::dialog` bitmap transitions (`crates/nui/src/widgets.rs`)**:
   - `Ui::capture_surface`, `Ui::freeze_surface(key, w, h, draw_fn)` (caches by `(key, w, h, dark, rem_bits)`, re-bakes in place on size/theme change), `Ui::draw_frozen_surface`, `Ui::thaw_surface`.
   - `Ui::dialog` shares private `dialog_chrome` between live and frozen passes: freezes shadow + panel + controls into 1 cached bitmap during open/close (`0.94 -> 1.0` scale, `10 px` slide, atomic fade, zero child bleed) and thaws to live interactive controls once settled open or closed.
   - 2 unit tests in `widgets.rs` (`freeze_surface_caches_rebuilds_on_change_and_thaws`, `dialog_transition_draws_cached_bitmap_and_thaws_when_settled`).
7. **Step 4 — `nui-demo` tab entrance (`crates/nui-demo/src/main.rs`)**:
   - Tab content wraps in `push_group` (`opacity 0 -> 1`, `dy 10 -> 0` over `0.22 s` `Ease::power4().out()`) on tab switches; settled on initial frame so `--screenshot` stays crisp.

## 2. Load-bearing gotchas (do not regress)

- **`ack_tick()` MUST run AFTER frame work** in `user_event`: acking before a slow render lets the ticker queue another `VsyncTick` while rendering, starving `about_to_wait` and spinning CPU.
- **Polynomial degree convention**: `power1` = `t^2` (Quad) .. `power4` = `t^5` (Quint); `none`/`linear` = `t^1`. Do not revert `power1` to degree 1.
- **Close curve dead zone**: `power4.ease_in` (`t^5`) sits at ~97% until halfway through the duration; keep overlay closes on `power2.ease_in` (`t^3`) at ~`0.16–0.22 s`.
- **Premultiplied RGBA8 for `kind = 6`**: straight alpha causes dark edge halos under bilinear scaling and wrong double-alpha over transparent shadow margins; keep `kind = 6` premultiplied (`kind = 5` remains straight-alpha for `soundApp_R` cover art compatibility).
- **Test runner flag**: run GPU pixel tests with `-- --test-threads=1` (`cargo test --workspace -- --test-threads=1`) so hidden winit GL contexts never contend across threads.

## 3. Verification state

- `cargo test --workspace -- --test-threads=1`: **124 tests passing** (23 `nui` lib + 7 `cached_surfaces` + 11 `scene_groups` + 69 `nui-anim` + 13 `nui-shell` + 1 `nui-anim` doctest), 0 failures.
- `cargo build -p nui-demo --release`: clean, 0 warnings in `nui-anim`, `nui`, `nui-demo`.
- Pre-existing untouched warning: `crates/nui-shell/src/window.rs:28` vs `pane_overlay.rs:88` (`InvalidateRect` clashing extern declaration).

## 4. Next-session candidates

1. **Commit & push** the uncommitted `cacheAsBitmap` + Step 4 + docs pass after David's visual check of `nui_demo.exe`.
2. **Adopt `cacheAsBitmap` further** where helpful (e.g., tab panel crossfade / heavy card drawers / dropdown menus if desired) — keep opt-in via `freeze_surface`/`thaw_surface`.
3. **Wire `nui-shell` `Chrome`** to `AnimEngine` (focus shade transitions + theme crossfade) and migrate `soundApp_R` onto `FrameTicker` + `nui::anim`.
4. **Fix the pre-existing `InvalidateRect` warning** in `crates/nui-shell/src/window.rs:28` (unify with `pane_overlay.rs:88`).
