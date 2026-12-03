# Spec — `nui-anim`: a general-purpose animation engine

Status: **implemented** (2026-12-02 — Steps 1–3 + `FrameTicker` landed in `ee4a809`; Step 4 + `cacheAsBitmap` `kind = 6` cached surfaces implemented on top, see `docs/handover-animation-engine.md`).
Target repo: `herrbasan/nUI_rust`. Reviewer: Gemini 5 (`gemini-neon-chat`).

> **Revision log.** v1 of this spec was reviewed and came back "not ready to
> implement". Eight blocking issues were raised; all were verified against the
> code and folded in. The substantive changes: `Engine` is split from
> `Timeline` (§3); `Scene` group support drops `scale` from v1 and grows
> per-kind handling plus three backend fixes (§8.1); the declarative-target
> path is redefined around a single-owner channel invariant (§5.1, §5.4); the
> channel handle becomes typed and generation-checked (§4.3); the `dt` clamp
> moves out of `nui-anim`'s way (§3); and playback (`play`/`pause`/`seek`/
> `reverse`/`time_scale`) is specified rather than implied (§5.6).

## 0. Why this exists

The current animation support in `crates/nui/src/widgets.rs` is a pull-based
approximation of a real engine, and it leaks into every widget:

- `UiState.anim_values: Vec<(u32, f32)>` — bool→f32 tweens, key = caller-mixed
  `id ^ 0x3400_0000`-style constants, progress stepped by `dt / duration` and
  eased on read with one fixed curve (`ease_in_out_strong`).
- `UiState.f32_anims: Vec<(u32, f32, f32, f32)>` — `(key, start, prev_target, t)`,
  retargets only when `|target - prev_target| > 0.5` (a magic threshold).
- `UiState.flash_values` — a bespoke 0.10 s press flash.
- Three easing functions exist; `ease_out_snappy` is dead code. There is no
  cubic-bezier solver, so `cubic-bezier(0.1, 0.9, 0.2, 1.0)` was *approximated*
  by a quartic curve.
- No completion callback of any kind, so "animate out, then remove the widget"
  is not expressible.
- `animate_bool` snaps to the target on the first frame it sees a key, so an
  element that appears has no way to animate *in*. The demo worked around this
  by hand-poking `ui.state.anim_values` with a magic key (`0x7AB0_0000`).

Three structural problems follow from the pull model:

1. **A widget that is not drawn never advances.** A hidden tab's animation
   freezes mid-flight and resumes from a stale value when the tab comes back.
2. **A widget drawn twice in one frame advances twice.** The engine's notion of
   time is "however many times someone asked".
3. **Animation cannot be scoped, sequenced, or cancelled as a unit.** There is
   no timeline, so "the panel fades and slides, then the dialog opens" is
   hand-written timing arithmetic spread across call sites.

The fourth gap is in the renderer: `Scene`/`QuadInstance` carry
`rect, uv_rect, fill_color, border_color, params, clip_rect` and nothing else.
There is **no opacity multiplier and no transform**, so a group fade means
alpha-fading every primitive by hand and a group slide means offsetting every
rect by hand. That is why the demo's tab transition could only slide, and why
it looked wrong without a tandem fade.

GSAP is the reference architecture for what replaces this. GSAP became 100% free
for all users (Webflow-funded, verified on gsap.com/pricing 2026-12-02), so
there are no licensing constraints on borrowing the *architecture*. This spec
does not port GSAP code; it borrows its ideas into idiomatic Rust.

Borrowed concepts, and the reason each matters:

- **Push-based ticker + timeline tree.** GSAP advances all tweens on a ticker
  and then rendering *reads* values. That fixes problems 1 and 2 above by
  construction: one tick = one advance, regardless of what is drawn.
- **Timeline as a tree of children with position parameters** (`"<"`, `">"`,
  `"+=0.1"`, labels) — sequencing without hand-rolled timing arithmetic.
- **Eases as a named catalog** (`power2.out`, `back.out`, `elastic.out`) plus a
  real `CustomEase`-style cubic-bezier solver, so a CSS bezier is exact rather
  than approximated.
- **Lifecycle callbacks** (`onStart` / `onComplete`) — the missing piece for
  exit animations.
- **Repeat / yoyo / stagger / keyframes** — cheap once the core exists.

Rejected on purpose: the plugin/harness system (it exists to teach JS how to
write DOM styles — Rust needs a typed channel model instead), dynamic property
bags on mutable JS objects, and the JS string-parsing value syntax
(`"+=20"`, `"random(-100,100)"`).

### 0.1 Deliberate divergences from GSAP

GSAP is the reference, not the target. Three places where this engine
intentionally differs, each because GSAP's design answers a JavaScript
constraint we do not have:

| GSAP | Here | Why |
|---|---|---|
| Many tweens may write the same target property; last render wins | **One active tween per channel, enforced** | GSAP writes into arbitrary mutable JS objects, where "who wins" is a rendering-order accident. A typed channel store can have one owner, and "two tweens fight" becomes a hard error instead of a subtle bug. |
| `overwrite: false` is the default; conflicts are resolved at render time | No `Overwrite` enum in v1 — the invariant replaces it | Same reason. GSAP's `overwrite` modes exist to tame its own looseness. |
| Callbacks are closures (`onComplete: fn`) | **Events drained by the host** | Rust closure lifetimes + re-entrancy into the engine's own borrow. The event queue covers the real use cases (see §7). |

## 1. Scope

The engine animates **numbers**, not pixels and not widgets. It must be usable
for UI chrome, for canvas/vector work, for data visualisation, and for
non-visual things (audio gain envelopes, simulation parameters). Nothing in
`nui-anim` may know what a pixel is.

In scope for v1:

- Deterministic, host-driven time (the engine owns no clock).
- Timeline tree: tweens and nested timelines, with position parameters.
- Ease catalog + exact cubic-bezier.
- Two authoring paths: declarative *toward* (CSS-transition-like) and explicit
  *tweens* (GSAP-like).
- Value store with typed channels, so any app-defined property can be animated.
- A single-owner invariant per channel.
- Lifecycle events (`Started`, `Completed`, `Interrupted`) for the host to
  react to.
- Playback control: `play`, `pause`, `seek`, `reverse`, `time_scale`.
- A `nui`-side integration: group opacity + offset on `Scene`, so a fade or
  slide is one value, not N manual lerps.

Out of scope for v1 (explicitly, so it is a decision not an omission):

- **Group `scale`.** It requires glyph resampling, `params` scaling, an origin,
  and it breaks the CPU glyph blitter's 1:1 texel assumption. Opacity and
  translation cover the actual use cases (the demo's panel fade+slide) with a
  fraction of the risk. Revisit once the group model has proven itself.
- **Physics / spring integration.** A damped spring needs state (stiffness,
  damping) that a bare `fn(f32) -> f32` cannot carry. If it is ever added it
  must be its own `Ease` variant, not `Custom`.
- Scrolling/gesture drivers (GSAP's ScrollTrigger analogue).
- Morphing, path following, SVG-style plugin surfaces.
- Multi-threaded evaluation. The engine is single-threaded and `!Sync`; an
  audio thread reads mirrored atomics, it does not touch the engine.
- Keyframes and stagger (see §5.5).

## 2. Crate and layering

New crate `crates/nui-anim`, **zero dependencies**.

Dependency direction:

```
nui-anim   (engine, zero deps)
   ↑
nui        (render, text, widgets — depends on nui-anim for widget animation)
   ↑
nui-shell  (window chrome, app runtime)
```

`nui-anim` must not know that `nui` exists. `nui` re-exports the parts widget
authors need (`nui::anim::*`), so app authors keep one import path.

`nui-anim` is a public, independently adoptable layer — usable by nDeck, by a
Rust nPM port, by a data-viz tool, with no `nui` dependency. It stays
`no_std`-clean (nothing in it needs the platform) so that door stays open.

## 3. Time model

The engine has **no internal clock**. The host calls `AnimEngine::tick(dt)`.
Everything else follows.

- `dt` is seconds, `f32`, supplied by the host, and must be finite and
  `>= 0.0` (else: panic — fail fast).
- **Lag smoothing** (GSAP `lagSmoothing(500, 33)`): if a frame takes longer
  than `threshold` (default 0.5 s), the engine advances the clock by
  `adjusted_lag` (default 1/60 s) instead. A native window that was occluded,
  or a layout that took 2 s, must not teleport every animation to its end
  state. This is a *global* correction, so everything stays in sync.
- **The `dt` clamp must not live in `nui-anim`'s way.** Today
  `UiState::begin_frame` clamps `dt` to `0.001..=0.05` (`widgets.rs:871`), which
  would make a 0.5 s lag threshold unreachable. The split is:
  - `UiState::begin_frame` measures the **raw** elapsed time and hands it to
    `anim.tick(raw_dt)`.
  - `nui-anim` applies lag smoothing internally and returns the **effective**
    `dt` it actually advanced by.
  - `UiState.dt` is set to that effective `dt`, so legacy consumers see the
    same clock the engine used. The 0.05 clamp is dropped from `dt` itself and
    becomes the engine's job.
- **Global time scale** on the engine: `engine.set_time_scale(0.5)` slows
  everything (useful for "pause all animations while a modal is open").
- **Local vs. parent time**: every timeline has a start offset in its parent
  and a duration; a child's local time is `(parent_time - child_start)` scaled
  by the child's time scale. Reversing or seeking a parent re-derives child
  time.
- `engine.is_active()` is true while any tween is running, any repeat is
  pending, or any channel has a declared target that is not yet reached. The
  host uses it to decide whether to request another frame (the "zero idle
  CPU" rule in `Agents.md`).

## 4. Value model

### 4.1 Animated values

```rust
pub enum AnimValue {
    Num(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Rgba([u8; 4]),
}
```

`Rgba` interpolates in **linear light** (sRGB decode → lerp → encode), matching
`nui`'s existing gamma LUT, because interpolating gamma-encoded bytes produces
the classic muddy midpoints. Alpha interpolates linearly.

### 4.2 Properties are typed by the app, not by the engine

The engine cannot know what "opacity" or "gain" means. The app declares its
own properties:

```rust
pub trait Animatable: Copy {
    fn to_value(self) -> AnimValue;
    fn from_value(v: AnimValue) -> Option<Self>;
}
// implemented for f32, [f32;2], [f32;3], [f32;4], [u8;4]

pub struct Prop<T> {
    id: u32,
    _marker: PhantomData<fn() -> T>,
}
```

A tween on `OPACITY` can only be given an `f32`; a tween on `GAIN` can only be
given an `f32`. Type errors are compile-time.

### 4.3 Channels: typed, interned, generation-checked

```rust
pub struct ObjectId(pub u32);          // the animated thing: a widget, a plot series, an audio voice
pub struct PropId(pub u32);            // the property within that thing

pub struct Channel<T> {
    index: ChannelIndex,               // packed (index: u32, gen: u32)
    _marker: PhantomData<fn() -> T>,
}
```

`Channel<T>` is **typed**: `Channel<f32>` and `Channel<[f32; 4]>` are
different types, so a channel cannot be used with the wrong value type. This is
the fix for v1 of this spec, where `Prop<T>` was immediately erased by an
untyped `ChannelIndex`.

Interning is **idempotent**: `engine.channel(obj, prop)` returns the existing
`Channel<T>` for a `(ObjectId, PropId)` pair, allocating on first sight. This
matters because `nui`'s widgets are **immediate-mode** — `Ui::button(id, …)`
and friends take a `u32` id and have no construction or destruction hook
(`crates/nui/src/widgets.rs`), so there is nowhere to allocate a channel or to
release one. Immediate-mode callers therefore use the id directly:

```rust
ui.anim_toward(engine.channel(id, HOVER_PROP), want, 0.15, ease);
```

Retained-mode callers (a canvas app, an audio engine, `nui-shell`'s chrome)
may pre-intern and store the `Channel<T>`.

**Generations.** `ChannelIndex` packs an index and a generation counter; the
slot carries the generation it was allocated with. `release(channel)` bumps the
generation and returns the slot to the free list, so a stale `Channel` handle
can never write into a reallocated slot. Reading a stale channel returns
`None` rather than the new occupant's value.

**Cleanup policy for immediate-mode channels.** A channel interned for a widget
id that later disappears stays interned forever unless released. v1 policy:
the engine exposes `release_object(obj)` which releases every channel of an
object, and `nui` calls it when a view unmounts. A sweep of never-touched
channels is a v1.1 concern (it needs an LRU or an idle-pass policy, and the
memory cost is a few dozen bytes per widget — not worth the complexity before
there is a leak).

### 4.4 The value store

```rust
struct Slot {
    gen: u32,
    value: AnimValue,          // last written value
    driver: Option<TweenId>,   // the tween currently driving it, if any
    target: Option<AnimValue>, // last declared target (declarative path)
    initialized: bool,
}
```

Rules:

- **One active tween per channel.** Starting a tween on a channel that already
  has a driver kills the old driver and emits `Interrupted` for it. This is
  the invariant that replaces GSAP's `overwrite` modes (§0.1).
- The engine writes a value only while a tween drives the channel.
- On completion the exact end value is written (§5.7) and the driver is
  cleared. The value stays until the app overwrites it.
- The app may write a value directly (`engine.set(channel, v)`); `set` kills
  any driver on that channel (emitting `Interrupted`) and writes immediately.
- Reads are pure; the invariant is about *writers*, not readers.

## 5. Authoring API

Two complementary paths, both writing into the same value store.

### 5.1 Declarative path — "toward"

The widget-facing path. Each frame a widget states the value it wants; the
engine reconciles.

```rust
// Every frame, in draw order:
let want = if hovered { 1.0 } else { 0.0 };
ui.anim_toward(ch_hover, want, 0.15, Ease::power2().out());
```

Reconciliation rules — this is the corrected definition:

1. **First sighting** (`!slot.initialized`): the slot is **snapped** to
   `want`. No tween is created and `is_active()` stays false. There is
   deliberately no implicit "animate in": an entrance must be *asked for*
   explicitly, because otherwise every widget that appears would animate on
   its first frame and the demo would flicker on startup.
2. **To animate in**, the app seeds the value first, then declares a different
   target:
   ```rust
   ui.anim_set(ch_panel, 0.0);              // seeds; kills any driver
   ui.anim_toward(ch_panel, 1.0, 0.2, ease); // animates 0.0 -> 1.0
   ```
   `anim_set` on an uninitialized slot initializes it without activating
   anything. `anim_set` *then* `anim_toward` in the same frame is the entrance
   recipe.
3. **Already heading there** (`slot.driver.is_some()` and the driver's end
   value equals `want`, within epsilon): nothing happens. No new tween, no
   restart. This is what keeps a held hover from restarting its fade every
   frame.
4. **Settled and equal** (`slot.driver.is_none()` and `slot.value ≈ want`):
   nothing happens. Nothing is allocated, `is_active()` stays false. This is
   what keeps zero idle CPU: a channel that has arrived must not spawn a
   zero-delta tween every frame.
5. **Otherwise**: a new tween is created from `slot.value` (the *current*
   value, not the old start) to `want`, with the requested duration and ease.
   Any existing driver on the channel is killed (`Interrupted`).
6. **Retargeting mid-flight** preserves the current value: the new tween
   starts from where the old one had got to. No discontinuity.
7. **Epsilon**: values are compared with a tolerance of `1e-4` (absolute for
   `f32`, per-component for vectors). Exact equality would restart tweens on
   floating-point noise.

**One-frame latency.** The engine ticks before the frame is drawn, and the
declarative call happens *during* the draw. A target declared on frame N
therefore starts moving on frame N+1. This is inherent to push-before-draw
immediate mode, is 16 ms at 60 Hz, and is accepted. The mitigation is that
`is_active()` is evaluated *after* the draw pass, so the host schedules frame
N+1 immediately and the animation is visible on the very next frame.

This path replaces `animate_bool` / `animate_f32` / `flash_alpha`.

### 5.2 Explicit path — tweens

The choreography path.

```rust
let mut tl = Timeline::new();
tl.to(ch_opacity, 1.0)
  .duration(0.2)
  .ease(Ease::power2().out());
tl.to(ch_offset_y, 0.0)
  .duration(0.2)
  .at(Position::PreviousEnd);
```

`Timeline::to(channel, value)` returns a `TweenBuilder` that borrows the
timeline mutably, so `.at(Position::…)` can re-sort the parent's children
correctly — a plain `&mut Tween` could not, because the parent's duration and
child ordering are the timeline's data, not the tween's.

The tween's `from` value is captured **when the tween starts**, not when it is
created (unless `.from(v)` says otherwise). That is what makes sequencing safe:
a tween placed at `t = 1.0` still starts from whatever the value is at that
moment.

`Timeline::set(channel, value)` writes a value at a point in the timeline
without animating (GSAP's `set`). Like GSAP's `immediateRender`, the *first*
time it is rendered it applies at once, so a delayed `set` does not leave the
old value on screen for the delay period.

### 5.3 Position parameters

```rust
pub enum Position {
    Start,                       // 0
    End,                         // end of the parent timeline
    Absolute(f32),
    After(f32),                  // relative to the parent's end
    Label(&'static str),
    LabelAfter(&'static str, f32),
    PreviousStart,               // "<"
    PreviousEnd,                 // ">"
    PreviousStartOffset(f32),    // "<1"
    PreviousEndOffset(f32),      // ">-1"
}
```

Labels live in the parent timeline: `tl.label("open", 0.4)`. A label that is
referenced but never defined is a **panic at add time** (fail fast, not a
silent fallback to 0).

### 5.4 Tweens

```rust
pub struct Tween {
    channel: ChannelIndex,
    from: Option<AnimValue>,   // None = capture at start
    to: AnimValue,
    duration: f32,
    delay: f32,
    ease: Ease,
    repeat: Repeat,            // count, repeat_delay, yoyo
    start: f32,                // resolved start time in the parent
    immediate: bool,           // apply `from`/`to` on first render
    events: EventMask,         // want Started / Completed
}
```

`Repeat { count: i32, repeat_delay: f32, yoyo: bool }` — `count: -1` repeats
forever; `count: 0` plays once.

`duration == 0.0` is legal and means "snap": the end value is written on the
first tick, with no division by zero and no easing applied.

**No `Overwrite` enum.** The single-owner invariant (§4.4) makes conflict
resolution structural. `Timeline::kill(channel)` and `Timeline::kill_object(obj)`
are the explicit cancellation verbs.

### 5.5 Keyframes and stagger (v1.1)

Both are sugar over the same primitive and are deferred deliberately:

- **Keyframes**: `tween.keyframes([(v0, 0.0), (v1, 0.15), (v2, 0.2)])` — a
  sequence of (value, duration) on one channel, sequenced back-to-back.
- **Stagger**: `tl.to_each(&channels, value).stagger(0.05, StaggerFrom::Start)`.

Neither is needed by anything in v1. Both are straightforward once the tween
primitive is solid, and both would have doubled the surface area of the
timeline's child model in the same change that introduces it. They ship in
v1.1 on demand.

### 5.6 Playback control

```rust
impl Timeline {
    pub fn play(&mut self);
    pub fn pause(&mut self);
    pub fn paused(&self) -> bool;
    pub fn reversed(&mut self);
    pub fn seek(&mut self, t: f32);
    pub fn time(&self) -> f32;
    pub fn progress(&self) -> f32;
    pub fn set_time_scale(&mut self, s: f32);
    pub fn kill(&mut self, channel: ChannelIndex);
    pub fn kill_object(&mut self, obj: ObjectId);
    pub fn clear(&mut self);
}
```

`seek` and `reverse` require that completed children still exist, so a
timeline has an `auto_remove_children` flag:

- **Engine root timeline**: `auto_remove_children = true` — fire-and-forget
  plus the declarative path. Finished tweens are dropped so the timeline does
  not grow without bound, and `is_active()` becomes false when nothing is left
  (this is what makes idle CPU zero; today's `anim_values` vec is never
  pruned).
- **User-created timelines**: `auto_remove_children = false` — so `seek`,
  `reverse` and `restart` can replay them. The caller owns the lifetime and
  calls `clear()`.

The declarative path and the engine root timeline are the same timeline: a
declarative target becomes a tween on the root, and the root's
`auto_remove_children` cleans it up.

### 5.7 Exactness on completion

When a non-repeating tween's local time reaches or exceeds its duration, the
engine writes the **exact** end value (`to`, or `from` on an odd yoyo
iteration) — not `lerp(from, to, ease(1.0))`, which drifts by ULPs and leaves
a value that is not exactly `1.0`. A test asserts exact equality at the end.

## 6. Eases

```rust
pub enum Ease {
    Linear,
    Power { exponent: u8, dir: Dir }, // 2..=5 (GSAP power1=quad .. power4=quint)
    Expo(Dir),
    Circ(Dir),
    Sine(Dir),
    Back { dir: Dir, overshoot: f32 },
    Elastic { dir: Dir, amplitude: f32, period: f32 },
    Bounce(Dir),
    Steps(u32),
    CubicBezier(f32, f32, f32, f32),
    Custom(fn(f32) -> f32),
}

pub enum Dir { In, Out, InOut }
```

- Constructors read like the CSS they replace:
  `Ease::power2().out()`, `Ease::back(1.7).out()`, `Ease::cubic_bezier(0.1, 0.9, 0.2, 1.0)`.
  The enum variants above are the storage; the constructors are the API.
- `Custom(fn(f32) -> f32)` is a plain function pointer — no boxing, no
  allocation, no `dyn` in the hot path. It cannot capture state, which is
  exactly why a parameterized spring needs its own variant (see §1).
- `CubicBezier` uses a real solver: Newton-Raphson with a bisection fallback,
  matching the CSS `cubic-bezier()` definition. This is what makes
  `ease_out_snappy`'s intended curve (`cubic-bezier(0.1, 0.9, 0.2, 1.0)`)
  exact instead of approximated. **`x1` and `x2` must be in `0.0..=1.0`** —
  outside that range the curve is not monotonic in x and the solver would
  diverge; such a bezier is a **panic** at construction.
- Direction is a parameter, not a separate variant — one implementation per
  curve family.

The existing helpers in `nui::widgets` (`ease_out_cubic`, `ease_in_out_strong`,
`ease_out_snappy`) are removed and replaced by the catalog:
`ease_out_cubic` → `Ease::power2().out()`.

## 7. Events

The engine cannot call into app code while holding its own mutable borrow, so
lifecycle is expressed as **events drained by the host**, not closures.

```rust
pub enum AnimEvent {
    Started     { channel: ChannelIndex, tween: TweenId },
    Completed   { channel: ChannelIndex, tween: TweenId },
    Interrupted { channel: ChannelIndex, tween: TweenId },
    TimelineCompleted { timeline: TimelineId },
}
```

The `tween` id distinguishes two sequential tweens on the same channel — the
event stream says *which* animation finished, not merely *where*.

```rust
pub fn drain_events(&mut self) -> std::vec::Drain<'_, AnimEvent>;
```

A `Drain`, not a `Vec`: the engine is drained once per frame by the host, and
allocating a fresh `Vec` every frame is avoidable.

The host dispatches:

```rust
for ev in ui.anim.drain_events() {
    match ev {
        AnimEvent::Completed { channel, .. } if channel == ch_panel => {
            self.pending_window_toggles.push("panel");
        }
        _ => {}
    }
}
```

This is sufficient for the motivating case ("fade out, then close the panel")
and keeps the engine free of lifetime and borrow gymnastics. Closures
(`on_complete`) are explicitly deferred — they are the GSAP-parity feature
that Rust's borrow rules make expensive, and the event queue covers the real
use cases.

**Ownership of draining.** The engine has exactly one drain point per frame.
`nui` drains the engine's events at the end of `UiState::end_frame` and
re-emits them into `UiState`'s own event list, so the host sees one queue
regardless of whether the animation came from `nui` or from the app's own
timeline.

## 8. `nui` integration

### 8.1 Scene groups (the renderer unlock)

`Scene` gains a group stack:

```rust
pub struct GroupState {
    pub opacity: f32,     // multiplier, 0..=1
    pub dx: f32,
    pub dy: f32,
}
```

```rust
impl Scene {
    pub fn push_group(&mut self, g: GroupState);
    pub fn pop_group(&mut self);
}
```

Every instance pushed while a group is active has the group's opacity
multiplied into `fill_color[3]`, and its rect offset by `(dx, dy)`.

**This is not a one-line change.** The instance format overloads its fields
per primitive kind, and three primitives need explicit handling:

| kind | what it is | group handling |
|---|---|---|
| 0 | sharp / rounded rect | `fill_color[3]` and `border_color[3]` × opacity; rect += (dx, dy) |
| 1, 2 | Swash / Fontdue glyph | `fill_color[3]` × opacity (see backend fix below); rect += (dx, dy) |
| 3 | SDF shadow | `fill_color[3]` × opacity; rect += (dx, dy) |
| 4 | AA capsule line | endpoints live in `border_color.xyzw` (`render.rs:388`), so the **two points** are translated, and the thickness in `params[0]` is untouched (no scale in v1) |
| 5 | RGBA image quad | `fill_color[3]` × opacity (see backend fix below); rect += (dx, dy) |

Three backend fixes are **part of Step 2**, not follow-ups:

1. **CPU glyph path ignores alpha.** `render.rs:1866` blends the raw coverage
   `cov` and never multiplies by `fill_color[3]`, so text would not fade on the
   CPU backend. The coverage must be scaled by the instance alpha.
2. **`kind = 5` ignores alpha on both backends.** The GPU shader
   (`render.rs:607`) uses only the sampled texture's alpha, and the CPU
   sampler (`render.rs:1849`) likewise. Both must multiply by `fill_color[3]`.
3. **GPU glyph atlas is `GL_NEAREST`** (`render.rs:1226`). Without `scale` this
   does not matter (nothing is resampled); if `scale` ever returns, the atlas
   filter must become `GL_LINEAR` or the text will be jagged.

**Clips.** `clip_rect` is in screen space. A group offset moves content but
not the clip, so a clip pushed *inside* a group must be offset by the same
`(dx, dy)` at push time. Clips pushed *outside* the group are unaffected.
Nested groups compose: opacity multiplies, offsets add.

**Overlays.** `begin_overlay()` switches to the overlay instance list with its
own clip stack. Overlay content is top-layer (select popups, the dropzone) and
is **not** affected by the group stack — it suspends the group stack exactly as
it suspends the clip stack.

**Static layer.** The CPU backend caches the instances before
`freeze_static()` into `static_cache` and reuses them across frames
(`render.rs:1544`). An animated group would therefore be baked into the cache.
Rule: **anything inside an animated group must live in the dynamic pass** (after
`freeze_static()`). `nui` enforces this by construction — groups are pushed by
the dynamic drawing code.

**Compositing caveat.** Per-primitive alpha multiplication is *not* CSS
compositing: two overlapping primitives inside a group both fade, so they show
each other through, whereas an offscreen-composited group would fade as a
unit. This is a known and accepted difference. It is also why the demo's
panel fade must not rely on overlapping translucent layers reading correctly.

**`scale` is not in v1.** See §1. With no scale, glyph bitmaps are never
resampled, `params[0]`/`params[1]` (radius, border width) need no scaling, and
the CPU glyph blitter's 1:1 texel assumption stays valid.

### 8.2 Widget integration

`UiState` owns the engine:

```rust
pub struct UiState {
    pub anim: AnimEngine,
    // ... existing fields
}
```

`Ui` exposes:

```rust
impl Ui {
    pub fn anim_set(&mut self, ch: Channel<f32>, v: f32);
    pub fn anim_toward(&mut self, ch: Channel<f32>, to: f32, dur: f32, ease: Ease);
    pub fn anim_value(&self, ch: Channel<f32>) -> Option<f32>;   // by value, not by reference
    pub fn push_group(&mut self, g: GroupState);
    pub fn pop_group(&mut self);
}
```

`anim_value` returns **by value** (`Option<T>`), not `Option<&AnimValue>`: a
returned reference would hold a borrow of `Ui` across the next
`ui.anim_toward(…)` or `ui.scene.…` call and the borrow checker would reject
the natural usage. `AnimValue` is `Copy`, so by-value costs nothing.

Widget migration is mechanical:

- `animate_bool(id ^ K, target, dur)` → `anim_toward(channel(id, PROP), target as f32, dur, Ease::power4().in_out())`.
- `animate_f32(id ^ K, target, dur)` → same, with the f32 target.
- `flash_alpha(id, held, clicked)` → **not** a plain `anim_toward`. The press
  flash snaps to 1.0 instantly (no 100 ms fade-in) and fades out over 0.10 s:
  ```rust
  if held || clicked {
      ui.anim_set(ch_flash, 1.0);                                  // snaps, kills any driver
  } else {
      ui.anim_toward(ch_flash, 0.0, 0.10, Ease::power3().out());
  }
  ```
  `anim_set` kills the running driver and writes immediately, which is the
  snap; `anim_toward` handles the fade-out. A naive
  `anim_toward(ch, if held {1.0} else {0.0}, 0.10, …)` would both fade the
  press *in* over 100 ms and drop the single-frame `clicked` case entirely.

The magic `id ^ 0x3400_0000` key space disappears. Immediate-mode widgets use
`(widget_id, prop)`; retained callers intern and store a `Channel<T>`.

### 8.3 Where the root timeline lives

`UiState.anim` is the engine; the engine owns the root timeline. `nui-shell`
needs the same engine for chrome animation, and a second window needs its own
value space — so the engine is **not** global:

- Each `UiState` owns one `AnimEngine`.
- A window that animates its chrome owns an engine per window.
- Cross-window choreography (a panel closing and a dialog opening in another
  window) is expressed by the *host* owning a third engine whose values the
  windows read — or, simpler in v1, by the host sequencing two independent
  timelines with its own timing. Cross-window *value* sharing is a v1.1
  question; v1 does not need it.

`nui-shell`'s `Chrome` gets its own `AnimEngine` (or borrows the window's),
which is how the chrome's focus shades and theme toggle become animatable
rather than instantaneous.

## 9. Determinism and testing

The engine takes `dt` explicitly, so tests advance time by hand:

```rust
let mut eng = AnimEngine::new();
let ch = eng.channel(ObjectId(1), PropId(1));
eng.timeline().to(ch, 1.0).duration(0.2).ease(Ease::linear());
eng.tick(0.1);
assert_eq!(eng.value(ch), Some(0.5));   // linear ease, exact
```

Required test coverage — these are the behaviours that were silently wrong
before, plus the ones the review flagged:

- **Push timing**: a tween advances exactly once per `tick`, regardless of how
  many times the value is read. Read the same value 10 times → same result.
- **Hidden-widget independence**: a tween on a channel nobody reads still
  completes on schedule.
- **Declarative first sighting**: `anim_toward` on an unseen channel sets the
  value to the target and leaves `is_active() == false` (no tween).
- **Declarative settled channel stays idle**: after a declarative tween
  completes and is removed, calling `anim_toward` with the same target for 10
  frames spawns no tween and keeps `is_active() == false`.
- **Declarative mid-flight retarget**: retargeting at `t = 0.5` starts from the
  current eased value (no discontinuity) and completes in the new duration.
- **Entrance**: seeding a channel with `anim_set` and then declaring a
  different target animates from the seeded value.
- **Ease catalog**: each named ease is checked at `t = 0`, `0.5`, `1` against
  its expected value; `CubicBezier` is checked against known CSS bezier output
  (e.g. `cubic-bezier(0.1, 0.9, 0.2, 1.0)` at `t = 0.5`).
- **Lag smoothing**: a `2.0 s` dt advances the clock by `1/60 s`, not `2.0 s`;
  a `0.02 s` dt advances by the full `0.02 s`.
- **Single-owner invariant**: a second tween on a channel kills the first; the
  first emits `Interrupted`, not `Completed`.
- **Generation safety**: `intern` → start a tween → `release` → intern a new
  channel reusing the slot → `tick` → the stale tween does not touch the new
  channel's value.
- **Position parameters**: `PreviousEnd`, `After(0.1)` and label resolution
  place children at the expected offsets.
- **Auto-removal**: a completed tween is removed from the root timeline and
  `is_active()` becomes false.
- **Timeline seek and reverse**: a user timeline (`auto_remove = false`)
  completes, then `seek(0.0)` and `reverse()` replay all children accurately.
- **Zero-duration tween**: `duration = 0.0` writes the exact end value on the
  first tick, with no NaN and no division by zero, and emits `Started` then
  `Completed`.
- **Exactness on completion**: the value at the end of a tween is *exactly* the
  end value, not `lerp(from, to, ease(1.0))`.
- **Rgba in linear light**: the midpoint of black and white is ≈ 188 (not
  128), and alpha interpolates linearly (0 → 255 midpoint is 128).
- **Repeat/yoyo**: cycle count and direction.
- **Fail-fast**: an undefined label panics at add time; an invalid bezier
  (`x1`/`x2` outside `0.0..=1.0`) panics at construction; a negative duration
  or a non-finite `dt`/`value` panics.
- **Scene groups, both backends**: a pixel test with `opacity = 0.5` and
  `(dx, dy) = (10, 20)` covering `kind = 0` (rounded rect + border), `kind = 1`
  (Swash text), `kind = 3` (shadow), `kind = 4` (capsule line) and `kind = 5`
  (image quad), on **both** the GPU and the CPU backend.

## 10. Migration plan

Four steps, each independently shippable and verifiable.

**Step 1 — the crate.** `crates/nui-anim` with the time model, value store,
ease catalog, tween, timeline, events, playback control and the test suite
above. No `nui` changes. This is where the engine's correctness is nailed
down.

**Step 2 — `Scene` groups and the backend fixes.** `push_group` / `pop_group`
in `nui::render`, applied at instance-push time, with the per-kind handling
and the three backend fixes from §8.1. Pixel-verified on both backends. No
behaviour change elsewhere.

**Step 3 — widget migration.** Replace `animate_bool` / `animate_f32` /
`flash_alpha` in `nui::widgets` with the declarative path, one channel per
animated property, keyed by `(widget_id, prop)`. Then re-run the demo's pixel
checks (header shades, button flash, tab indicator, popup fade, sidebar
collapse, link-list tray) and compare against the current captures.

**Step 4 (separate session) — the demo's entrance animation.** With groups
and completion events in place, the tab panel gets the CSS-parity transition
it could not have before: opacity `0 → 1` and a `translateY` slide, together,
over `0.2 s` with `ease-out`. The current hack (`0x7AB0_0000` key seeding in
`nui-demo`) is deleted.

## 11. Risks

- **Group transform on the CPU.** Offsetting per instance costs a multiply-add
  per primitive. At ~3–5k instances per frame this should be negligible, but it
  is on the hot path and must be measured, not assumed.
- **Backend fixes are load-bearing.** The three fixes in §8.1 change existing
  rendering paths. Each needs its own pixel check against the pre-change
  output, because a wrong alpha multiply shows up as a subtly wrong image
  everywhere, not as a crash.
- **Static cache interaction.** Content inside an animated group must not be
  frozen static. A mistake here shows as an animation that does not move.
- **Scrollbar and virtual-list hot paths.** The 10k-row virtual list redraws
  visible rows only; if any row uses an animated channel, the value must be
  *read*, not the animation driven, per row.
- **Channel lifetime.** Generation counters must be bumped on release, in the
  slot *and* the handle, or a stale tween can write into a reallocated slot.
- **Two clocks.** `nui`'s `UiState::begin_frame` measures `dt` today; after
  Step 3 the engine's lag-smoothed `dt` is the only clock (§3). Two clocks
  disagreeing by a frame is a bug that looks like "animation is slightly
  wrong".

## 12. Open questions

- Should `nui-anim` expose a `Spring` ease? A closed-form damped spring needs
  parameters, so it must be an `Ease::Spring { stiffness, damping }` variant
  rather than `Custom`. Deferred until something needs it.
- Should `nui-anim` be `no_std`? It has no platform dependencies today;
  keeping it `no_std`-clean costs nothing.
- Should there be a `Sequence` helper (an array of tweens auto-chained) or is
  `Position::PreviousEnd` enough? For v1, `PreviousEnd` is enough.
- Should the declarative path live in `nui-anim` or in `nui`? It is engine
  logic (reconciliation against the value store), so it belongs in
  `nui-anim`; `nui` only wraps it in `Ui` sugar.
