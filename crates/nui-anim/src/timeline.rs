//! The timeline tree: tweens, nested timelines, position parameters (§5.2–5.7).

use core::marker::PhantomData;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::ease::Ease;
use crate::events::EventMask;
use crate::value::{Animatable, AnimValue, Channel, ChannelIndex, ObjectId};

static NEXT_TWEEN_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_TIMELINE_ID: AtomicU64 = AtomicU64::new(1);

/// Unique id of a tween.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TweenId(pub u64);

/// Unique id of a timeline.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TimelineId(pub u64);

/// Monotonically increasing tween id.
pub fn next_tween_id() -> TweenId {
    TweenId(NEXT_TWEEN_ID.fetch_add(1, Ordering::Relaxed))
}

/// Monotonically increasing timeline id.
pub fn next_timeline_id() -> TimelineId {
    TimelineId(NEXT_TIMELINE_ID.fetch_add(1, Ordering::Relaxed))
}

/// Where a child sits inside its parent timeline (§5.3).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Position {
    /// The very beginning of the parent.
    Start,
    /// The end of the parent timeline's content.
    End,
    /// An explicit time on the parent's clock.
    Absolute(f32),
    /// Relative to the parent's end.
    After(f32),
    /// The time of a label defined in the parent.
    Label(&'static str),
    /// Relative to a label defined in the parent.
    LabelAfter(&'static str, f32),
    /// The start of the previously added child (`"<"`).
    PreviousStart,
    /// The end of the previously added child (`">"`).
    PreviousEnd,
    /// The start of the previously added child, plus an offset (`"<1"`).
    PreviousStartOffset(f32),
    /// The end of the previously added child, plus an offset (`">-1"`).
    PreviousEndOffset(f32),
}

/// How a tween repeats (§5.4).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Repeat {
    /// Extra plays after the first. `0` plays once, `-1` repeats forever.
    pub count: i32,
    /// Pause between iterations.
    pub repeat_delay: f32,
    /// Play alternate iterations backwards.
    pub yoyo: bool,
}

impl Default for Repeat {
    fn default() -> Self {
        Repeat {
            count: 0,
            repeat_delay: 0.0,
            yoyo: false,
        }
    }
}

impl Repeat {
    pub fn new(count: i32, repeat_delay: f32, yoyo: bool) -> Repeat {
        Repeat {
            count,
            repeat_delay,
            yoyo,
        }
    }

    pub fn validate(&self) {
        assert!(
            self.count >= -1,
            "nui-anim: repeat count must be >= -1 (0 = play once, -1 = forever), got {}",
            self.count
        );
        assert!(
            self.repeat_delay.is_finite() && self.repeat_delay >= 0.0,
            "nui-anim: repeat delay must be finite and >= 0"
        );
    }

    /// Number of plays (`count` extra plays plus the first one).
    pub fn iterations(&self) -> i32 {
        if self.count < 0 {
            i32::MAX
        } else {
            self.count + 1
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TweenKind {
    /// A tween that animates from `from` to `to`.
    To,
    /// A `set` — writes its end value without animating.
    Set,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TweenState {
    Pending,
    Running,
    Completed,
    Killed,
}

/// One animation of one channel (§5.4).
#[derive(Clone, Debug)]
pub struct Tween {
    pub id: TweenId,
    pub channel: ChannelIndex,
    pub object: ObjectId,
    /// Explicit start value; `None` captures the channel's value at start time.
    pub from: Option<AnimValue>,
    pub to: AnimValue,
    pub duration: f32,
    pub delay: f32,
    pub ease: Ease,
    pub repeat: Repeat,
    /// Resolved start time inside the parent timeline.
    pub start: f32,
    /// Apply the start value on the first render.
    pub immediate: bool,
    /// Which lifecycle events this tween reports.
    pub events: EventMask,
    pub(crate) kind: TweenKind,
    pub(crate) state: TweenState,
    pub(crate) captured: Option<AnimValue>,
    /// Set once this tween's `Interrupted` event has been reported, so that a
    /// kill is never announced twice.
    pub(crate) interrupted: bool,
}

impl Tween {
    /// The value this tween starts from.
    pub fn from_value(&self) -> AnimValue {
        self.from.or(self.captured).unwrap_or(self.to)
    }

    /// The tween's own span (delay included) on the parent's clock.
    pub fn span(&self) -> f32 {
        self.delay + self.animation_span()
    }

    /// The span of the animation itself, excluding the delay.
    pub fn animation_span(&self) -> f32 {
        if self.repeat.count < 0 {
            return f32::INFINITY;
        }
        let iterations = self.repeat.iterations() as f32;
        iterations * self.duration + (iterations - 1.0) * self.repeat.repeat_delay
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.state, TweenState::Completed | TweenState::Killed)
    }
}

/// Pending tween configuration, resolved when the builder is dropped.
pub(crate) struct TweenSpec {
    pub channel: ChannelIndex,
    pub object: ObjectId,
    pub from: Option<AnimValue>,
    pub to: AnimValue,
    pub duration: f32,
    pub delay: f32,
    pub ease: Ease,
    pub repeat: Repeat,
    pub position: Position,
    pub immediate: bool,
    pub events: EventMask,
    pub kind: TweenKind,
}

/// Fluent builder for one tween (§5.2).
///
/// The builder borrows the parent timeline so that `.at(Position::…)` can
/// re-sort the parent's children correctly.
pub struct TweenBuilder<'a, T: Animatable> {
    tl: &'a mut Timeline,
    spec: Option<TweenSpec>,
    id: TweenId,
    _marker: PhantomData<fn() -> T>,
}

impl<'a, T: Animatable> TweenBuilder<'a, T> {
    pub(crate) fn new(tl: &'a mut Timeline, spec: TweenSpec, id: TweenId) -> Self {
        TweenBuilder {
            tl,
            spec: Some(spec),
            id,
            _marker: PhantomData,
        }
    }

    fn spec_mut(&mut self) -> &mut TweenSpec {
        self.spec.as_mut().expect("nui-anim: tween spec missing")
    }

    /// The tween's id (stable before the tween is pushed).
    pub fn id(&self) -> TweenId {
        self.id
    }

    /// Explicit start value. Without it the channel's value is captured when
    /// the tween starts.
    pub fn from(mut self, v: T) -> Self {
        v.validate();
        self.spec_mut().from = Some(v.to_value());
        self
    }

    pub fn duration(mut self, d: f32) -> Self {
        assert!(
            d.is_finite() && d >= 0.0,
            "nui-anim: tween duration must be finite and >= 0, got {}",
            d
        );
        self.spec_mut().duration = d;
        self
    }

    pub fn delay(mut self, d: f32) -> Self {
        assert!(
            d.is_finite() && d >= 0.0,
            "nui-anim: tween delay must be finite and >= 0, got {}",
            d
        );
        self.spec_mut().delay = d;
        self
    }

    pub fn ease(mut self, e: Ease) -> Self {
        self.spec_mut().ease = e;
        self
    }

    pub fn repeat(mut self, r: Repeat) -> Self {
        r.validate();
        self.spec_mut().repeat = r;
        self
    }

    pub fn repeat_count(mut self, count: i32) -> Self {
        self.spec_mut().repeat.count = count;
        self.spec_mut().repeat.validate();
        self
    }

    pub fn repeat_delay(mut self, d: f32) -> Self {
        assert!(
            d.is_finite() && d >= 0.0,
            "nui-anim: repeat delay must be finite and >= 0, got {}",
            d
        );
        self.spec_mut().repeat.repeat_delay = d;
        self
    }

    pub fn yoyo(mut self, y: bool) -> Self {
        self.spec_mut().repeat.yoyo = y;
        self
    }

    /// Where this tween sits on the parent's clock.
    pub fn at(mut self, pos: Position) -> Self {
        self.spec_mut().position = pos;
        self
    }

    /// Apply the start value on the first render.
    pub fn immediate(mut self, immediate: bool) -> Self {
        self.spec_mut().immediate = immediate;
        self
    }

    /// Filter the lifecycle events this tween reports.
    pub fn events(mut self, mask: EventMask) -> Self {
        self.spec_mut().events = mask;
        self
    }
}

impl<T: Animatable> Drop for TweenBuilder<'_, T> {
    fn drop(&mut self) {
        if let Some(spec) = self.spec.take() {
            let id = self.id;
            self.tl.push_tween(spec, id);
        }
    }
}

/// A child of a timeline: a tween or a nested timeline.
pub(crate) enum Child {
    Tween { tween: Tween, seq: u32 },
    Timeline { tl: Timeline, seq: u32 },
}

impl Child {
    pub(crate) fn start(&self) -> f32 {
        match self {
            Child::Tween { tween, .. } => tween.start,
            Child::Timeline { tl, .. } => tl.start_offset,
        }
    }

    pub(crate) fn span(&self) -> f32 {
        match self {
            Child::Tween { tween, .. } => tween.span(),
            Child::Timeline { tl, .. } => tl.span_in_parent(),
        }
    }

    pub(crate) fn seq(&self) -> u32 {
        match self {
            Child::Tween { seq, .. } => *seq,
            Child::Timeline { seq, .. } => *seq,
        }
    }

    pub(crate) fn is_done(&self) -> bool {
        match self {
            Child::Tween { tween, .. } => tween.is_finished(),
            Child::Timeline { tl, .. } => tl.completed,
        }
    }
}

/// A timeline: an ordered tree of tweens and nested timelines (§5.2).
pub struct Timeline {
    pub id: TimelineId,
    children: Vec<Child>,
    labels: Vec<(&'static str, f32)>,
    time: f32,
    paused: bool,
    reversed: bool,
    time_scale: f32,
    auto_remove_children: bool,
    completed: bool,
    is_root: bool,
    seq_counter: u32,
    start_offset: f32,
}

impl Timeline {
    /// A user timeline: children are kept so it can be seeked and replayed.
    pub fn new() -> Timeline {
        Timeline {
            id: next_timeline_id(),
            children: Vec::new(),
            labels: Vec::new(),
            time: 0.0,
            paused: false,
            reversed: false,
            time_scale: 1.0,
            auto_remove_children: false,
            completed: false,
            is_root: false,
            seq_counter: 0,
            start_offset: 0.0,
        }
    }

    pub(crate) fn root() -> Timeline {
        let mut tl = Timeline::new();
        tl.auto_remove_children = true;
        tl.is_root = true;
        tl
    }

    // ---------------------------------------------------------------- authoring

    /// Animate a channel to `to`.
    pub fn to<T: Animatable>(&mut self, ch: Channel<T>, to: T) -> TweenBuilder<'_, T> {
        to.validate();
        let id = next_tween_id();
        let spec = TweenSpec {
            channel: ch.raw(),
            object: ch.object(),
            from: None,
            to: to.to_value(),
            duration: 0.0,
            delay: 0.0,
            ease: Ease::Linear,
            repeat: Repeat::default(),
            position: Position::End,
            immediate: false,
            events: EventMask::default(),
            kind: TweenKind::To,
        };
        TweenBuilder::new(self, spec, id)
    }

    /// Write a value at a point in the timeline without animating.
    pub fn set<T: Animatable>(&mut self, ch: Channel<T>, value: T) -> TweenBuilder<'_, T> {
        value.validate();
        let id = next_tween_id();
        let spec = TweenSpec {
            channel: ch.raw(),
            object: ch.object(),
            from: None,
            to: value.to_value(),
            duration: 0.0,
            delay: 0.0,
            ease: Ease::Linear,
            repeat: Repeat::default(),
            position: Position::End,
            immediate: true,
            events: EventMask::default(),
            kind: TweenKind::Set,
        };
        TweenBuilder::new(self, spec, id)
    }

    /// Nest a timeline inside this one.
    pub fn add_timeline(&mut self, child: Timeline) -> TimelineBuilder<'_> {
        let id = child.id;
        TimelineBuilder {
            tl: self,
            child: Some(child),
            position: Position::End,
            id,
        }
    }

    /// Define a label at `time` on this timeline's clock.
    pub fn label(&mut self, name: &'static str, time: f32) {
        assert!(
            time.is_finite() && time >= 0.0,
            "nui-anim: label time must be finite and >= 0, got {}",
            time
        );
        self.labels.retain(|(n, _)| *n != name);
        self.labels.push((name, time));
    }

    /// Define a label at the current end of this timeline's content.
    pub fn label_at_end(&mut self, name: &'static str) {
        let t = self.content_end();
        self.label(name, t);
    }

    pub(crate) fn push_tween(&mut self, spec: TweenSpec, id: TweenId) {
        let seq = self.next_seq();
        let start = self.resolve_position(&spec.position);
        let tween = Tween {
            id,
            channel: spec.channel,
            object: spec.object,
            from: spec.from,
            to: spec.to,
            duration: spec.duration,
            delay: spec.delay,
            ease: spec.ease,
            repeat: spec.repeat,
            start,
            immediate: spec.immediate,
            events: spec.events,
            kind: spec.kind,
            state: TweenState::Pending,
            captured: None,
            interrupted: false,
        };
        self.children.push(Child::Tween { tween, seq });
        self.sort_children();
    }

    pub(crate) fn push_child_timeline(&mut self, mut child: Timeline, position: Position) {
        let seq = self.next_seq();
        child.start_offset = self.resolve_position(&position);
        self.children.push(Child::Timeline { tl: child, seq });
        self.sort_children();
    }

    fn next_seq(&mut self) -> u32 {
        self.seq_counter += 1;
        self.seq_counter
    }

    fn sort_children(&mut self) {
        self.children.sort_by(|a, b| {
            a.start()
                .partial_cmp(&b.start())
                .unwrap_or(core::cmp::Ordering::Equal)
        });
    }

    fn previous_child(&self) -> Option<&Child> {
        self.children
            .iter()
            .max_by_key(|c| c.seq())
    }

    fn resolve_position(&self, pos: &Position) -> f32 {
        match pos {
            Position::Start => 0.0,
            Position::End => self.end_anchor(),
            Position::Absolute(t) => {
                assert!(
                    t.is_finite() && *t >= 0.0,
                    "nui-anim: absolute position must be finite and >= 0, got {}",
                    t
                );
                *t
            }
            Position::After(d) => {
                assert!(
                    d.is_finite(),
                    "nui-anim: relative position must be finite"
                );
                self.end_anchor() + d
            }
            Position::Label(name) => self.label_time(name),
            Position::LabelAfter(name, d) => {
                assert!(
                    d.is_finite(),
                    "nui-anim: relative position must be finite"
                );
                self.label_time(name) + d
            }
            Position::PreviousStart => self
                .previous_child()
                .map(|c| c.start())
                .unwrap_or(0.0),
            Position::PreviousEnd => self
                .previous_child()
                .map(|c| c.start() + c.span())
                .unwrap_or(0.0),
            Position::PreviousStartOffset(d) => {
                assert!(
                    d.is_finite(),
                    "nui-anim: relative position must be finite"
                );
                self.previous_child().map(|c| c.start()).unwrap_or(0.0) + d
            }
            Position::PreviousEndOffset(d) => {
                assert!(
                    d.is_finite(),
                    "nui-anim: relative position must be finite"
                );
                self.previous_child().map(|c| c.start() + c.span()).unwrap_or(0.0) + d
            }
        }
    }

    /// The root timeline anchors new children at "now"; user timelines append
    /// at the end of their content.
    fn end_anchor(&self) -> f32 {
        if self.is_root {
            self.time
        } else {
            self.content_end()
        }
    }

    fn label_time(&self, name: &str) -> f32 {
        match self.labels.iter().find(|(n, _)| *n == name) {
            Some((_, t)) => *t,
            None => panic!(
                "nui-anim: label {:?} is not defined on this timeline",
                name
            ),
        }
    }

    /// The end of this timeline's content (ignoring infinite children).
    pub fn content_end(&self) -> f32 {
        let mut end = 0.0f32;
        for c in &self.children {
            let e = c.start() + c.span();
            if e.is_finite() && e > end {
                end = e;
            }
        }
        end
    }

    // ------------------------------------------------------------------ playback

    pub fn play(&mut self) {
        let was_reversed = self.reversed;
        self.reversed = false;
        self.paused = false;
        if self.completed || was_reversed {
            // A finished (or wound-back) timeline has to be re-armed: its
            // children sit at the states the last pass left them in.
            self.completed = false;
            self.reset_children();
        }
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Play backwards from the current position.
    pub fn reverse(&mut self) {
        self.reversed = true;
        self.paused = false;
        self.completed = false;
        self.reset_children();
    }

    pub fn is_reversed(&self) -> bool {
        self.reversed
    }

    pub fn set_reversed(&mut self, rev: bool) {
        self.reversed = rev;
        self.completed = false;
        self.reset_children();
    }

    /// Move the playhead. Children are re-armed so they replay accurately.
    pub fn seek(&mut self, t: f32) {
        assert!(
            t.is_finite() && t >= 0.0,
            "nui-anim: seek target must be finite and >= 0, got {}",
            t
        );
        self.time = t;
        self.completed = false;
        self.reset_children();
    }

    pub fn time(&self) -> f32 {
        self.time
    }

    /// The timeline's total content duration.
    pub fn duration(&self) -> f32 {
        let mut end = 0.0f32;
        for c in &self.children {
            let e = c.start() + c.span();
            if !e.is_finite() {
                return f32::INFINITY;
            }
            if e > end {
                end = e;
            }
        }
        end
    }

    pub fn progress(&self) -> f32 {
        let d = self.duration();
        if d > 0.0 && d.is_finite() {
            (self.time / d).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn set_time_scale(&mut self, s: f32) {
        assert!(
            s.is_finite() && s >= 0.0,
            "nui-anim: timeline time scale must be finite and >= 0, got {}",
            s
        );
        self.time_scale = s;
    }

    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }

    /// Remove every child.
    pub fn clear(&mut self) {
        self.children.clear();
        self.completed = false;
    }

    /// Cancel every tween in this subtree that drives `channel`.
    pub fn kill(&mut self, channel: ChannelIndex) {
        for c in &mut self.children {
            match c {
                Child::Tween { tween, .. } => {
                    if tween.channel == channel {
                        tween.state = TweenState::Killed;
                    }
                }
                Child::Timeline { tl, .. } => tl.kill(channel),
            }
        }
    }

    /// Cancel every tween in this subtree that drives a property of `obj`.
    pub fn kill_object(&mut self, obj: ObjectId) {
        for c in &mut self.children {
            match c {
                Child::Tween { tween, .. } => {
                    if tween.object == obj {
                        tween.state = TweenState::Killed;
                    }
                }
                Child::Timeline { tl, .. } => tl.kill_object(obj),
            }
        }
    }

    // --------------------------------------------------------------- inspection

    /// Start time of every tween child, in child order.
    pub fn tween_starts(&self) -> Vec<f32> {
        self.children
            .iter()
            .filter_map(|c| match c {
                Child::Tween { tween, .. } => Some(tween.start),
                Child::Timeline { .. } => None,
            })
            .collect()
    }

    /// Ids of every tween child, in child order.
    pub fn tween_ids(&self) -> Vec<TweenId> {
        self.children
            .iter()
            .filter_map(|c| match c {
                Child::Tween { tween, .. } => Some(tween.id),
                Child::Timeline { .. } => None,
            })
            .collect()
    }

    // --------------------------------------------------------------- internals

    pub(crate) fn auto_remove_children(&self) -> bool {
        self.auto_remove_children
    }

    pub(crate) fn is_root(&self) -> bool {
        self.is_root
    }

    pub(crate) fn set_completed(&mut self, v: bool) {
        self.completed = v;
    }

    pub(crate) fn completed(&self) -> bool {
        self.completed
    }

    pub(crate) fn children_mut(&mut self) -> &mut Vec<Child> {
        &mut self.children
    }

    pub(crate) fn children(&self) -> &[Child] {
        &self.children
    }

    pub(crate) fn set_time(&mut self, t: f32) {
        self.time = t;
    }

    /// The span this timeline occupies in its parent.
    pub(crate) fn span_in_parent(&self) -> f32 {
        let d = self.duration();
        if self.time_scale <= 0.0 {
            return f32::INFINITY;
        }
        d / self.time_scale
    }

    fn reset_children(&mut self) {
        for c in &mut self.children {
            match c {
                Child::Tween { tween, .. } => {
                    tween.state = TweenState::Pending;
                }
                Child::Timeline { tl, .. } => {
                    tl.completed = false;
                    tl.reset_children();
                }
            }
        }
    }
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline::new()
    }
}

/// Fluent builder for a nested timeline.
pub struct TimelineBuilder<'a> {
    tl: &'a mut Timeline,
    child: Option<Timeline>,
    position: Position,
    id: TimelineId,
}

impl TimelineBuilder<'_> {
    /// The nested timeline's id.
    pub fn id(&self) -> TimelineId {
        self.id
    }

    /// Where the nested timeline sits on the parent's clock.
    pub fn at(mut self, pos: Position) -> Self {
        self.position = pos;
        self
    }

    /// The nested timeline's own time scale.
    pub fn time_scale(mut self, s: f32) -> Self {
        if let Some(child) = self.child.as_mut() {
            child.set_time_scale(s);
        }
        self
    }
}

impl Drop for TimelineBuilder<'_> {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            let position = self.position;
            self.tl.push_child_timeline(child, position);
        }
    }
}
