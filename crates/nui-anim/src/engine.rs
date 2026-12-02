//! The engine: value store, interning, evaluation and events.

use std::collections::HashMap;

use crate::ease::Ease;
use crate::events::{AnimEvent, EventMask};
use crate::timeline::{
    next_tween_id, Child, Position, Repeat, Timeline, TimelineId, Tween, TweenId, TweenKind,
    TweenSpec, TweenState,
};
use crate::value::{Animatable, AnimValue, Channel, ChannelIndex, ObjectId, Prop, PropId, ValueKind};

/// One animated property's storage.
struct Slot {
    gen: u32,
    value: AnimValue,
    /// The tween currently driving this channel, if any.
    driver: Option<TweenId>,
    /// The end value of the driving tween.
    driver_target: Option<AnimValue>,
    /// The last declared target (declarative path).
    target: Option<AnimValue>,
    initialized: bool,
    object: ObjectId,
    prop: PropId,
    kind: ValueKind,
    /// Interned (as opposed to free-listed) — a slot is live while it is in
    /// the intern map.
    live: bool,
}

impl Slot {
    fn new(object: ObjectId, prop: PropId, kind: ValueKind) -> Slot {
        Slot {
            gen: 1,
            value: kind.zero(),
            driver: None,
            driver_target: None,
            target: None,
            initialized: false,
            object,
            prop,
            kind,
            live: true,
        }
    }

    fn index(&self, idx: u32) -> ChannelIndex {
        ChannelIndex::new(idx, self.gen)
    }
}

/// A killed tween, with everything needed to report the interruption.
struct KillHit {
    id: TweenId,
    channel: ChannelIndex,
    mask: EventMask,
}

/// The animation engine (§3–§7).
///
/// The engine owns no clock: the host drives it with [`AnimEngine::tick`].
pub struct AnimEngine {
    slots: Vec<Slot>,
    free: Vec<u32>,
    /// `(ObjectId, PropId)` -> slot index.
    intern: HashMap<(u32, u32), u32>,
    /// Top-level timelines. Index 0 is the engine root.
    timelines: Vec<Option<Timeline>>,
    events: Vec<AnimEvent>,
    time_scale: f32,
    lag_threshold: f32,
    lag_adjusted: f32,
    /// Tweens killed while their own timeline was under evaluation. That tree
    /// is not reachable from `timelines` while it is taken out, so the kill
    /// lands on the next sweep. The flag says whether the tween owned its
    /// channel when it was killed.
    pending_kills: Vec<(TweenId, bool)>,
    /// True while a timeline tree is being evaluated.
    evaluating: bool,
}

impl AnimEngine {
    pub fn new() -> AnimEngine {
        AnimEngine {
            slots: Vec::new(),
            free: Vec::new(),
            intern: HashMap::new(),
            timelines: vec![Some(Timeline::root())],
            events: Vec::new(),
            time_scale: 1.0,
            lag_threshold: 0.5,
            lag_adjusted: 1.0 / 60.0,
            pending_kills: Vec::new(),
            evaluating: false,
        }
    }

    // ------------------------------------------------------------------ channels

    /// Intern a channel for `(obj, prop)`. Idempotent: the same pair always
    /// yields the same channel.
    pub fn channel<T: Animatable>(&mut self, obj: ObjectId, prop: Prop<T>) -> Channel<T> {
        self.channel_raw::<T>(obj, prop.id())
    }

    /// Intern a channel from a raw property id.
    pub fn channel_raw<T: Animatable>(&mut self, obj: ObjectId, prop: PropId) -> Channel<T> {
        let key = (obj.0, prop.0);
        if let Some(&idx) = self.intern.get(&key) {
            let slot = &self.slots[idx as usize];
            assert!(
                slot.kind == T::kind(),
                "nui-anim: object {} property {} is already interned as {:?}, not {:?}",
                obj.0,
                prop.0,
                slot.kind,
                T::kind()
            );
            return Channel::new(ChannelIndex::new(idx, slot.gen), obj);
        }

        let idx = match self.free.pop() {
            Some(i) => i as usize,
            None => {
                self.slots.push(Slot::new(obj, prop, T::kind()));
                self.slots.len() - 1
            }
        };
        let gen = self.slots[idx].gen;
        {
            let slot = &mut self.slots[idx];
            slot.object = obj;
            slot.prop = prop;
            slot.kind = T::kind();
            slot.value = T::kind().zero();
            slot.driver = None;
            slot.driver_target = None;
            slot.target = None;
            slot.initialized = false;
            slot.live = true;
        }
        self.intern.insert(key, idx as u32);
        Channel::new(ChannelIndex::new(idx as u32, gen), obj)
    }

    /// Release a channel: bump its generation, return the slot to the free
    /// list and drop it from the intern map.
    pub fn release<T>(&mut self, ch: Channel<T>) {
        self.release_index(ch.raw());
    }

    fn release_index(&mut self, ch: ChannelIndex) {
        let idx = ch.index as usize;
        if idx >= self.slots.len() {
            return;
        }
        if self.slots[idx].gen != ch.gen {
            return;
        }
        if let Some(driver) = self.slots[idx].driver {
            self.request_kill(driver);
        }
        let (object, prop) = {
            let slot = &self.slots[idx];
            (slot.object, slot.prop)
        };
        self.intern.remove(&(object.0, prop.0));
        let slot = &mut self.slots[idx];
        slot.gen += 1;
        slot.value = slot.kind.zero();
        slot.driver = None;
        slot.driver_target = None;
        slot.target = None;
        slot.initialized = false;
        slot.live = false;
        self.free.push(idx as u32);
    }

    /// Release every channel belonging to `obj`.
    pub fn release_object(&mut self, obj: ObjectId) {
        let idxs: Vec<u32> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.live && s.object == obj)
            .map(|(i, _)| i as u32)
            .collect();
        for i in idxs {
            let gen = self.slots[i as usize].gen;
            self.release_index(ChannelIndex::new(i, gen));
        }
    }

    /// The current value of a channel. `None` when the handle is stale or the
    /// channel was never written.
    pub fn value<T: Animatable>(&self, ch: Channel<T>) -> Option<T> {
        let idx = ch.raw().index as usize;
        let slot = self.slots.get(idx)?;
        if slot.gen != ch.raw().gen {
            return None;
        }
        if !slot.initialized {
            return None;
        }
        T::from_value(slot.value)
    }

    /// Write a value immediately. Kills any tween driving the channel
    /// (`Interrupted`) and clears the declared target.
    pub fn set<T: Animatable>(&mut self, ch: Channel<T>, value: T) {
        value.validate();
        let idx = ch.raw().index as usize;
        if idx >= self.slots.len() {
            return;
        }
        if self.slots[idx].gen != ch.raw().gen {
            return;
        }
        if let Some(driver) = self.slots[idx].driver {
            self.request_kill(driver);
        }
        let slot = &mut self.slots[idx];
        slot.value = value.to_value();
        slot.initialized = true;
        slot.target = None;
        slot.driver = None;
        slot.driver_target = None;
    }

    // -------------------------------------------------------------- declarative

    /// Reconcile a channel towards `want` (§5.1).
    ///
    /// * first sighting: snap, no tween;
    /// * already heading there: nothing;
    /// * settled and equal: nothing;
    /// * otherwise: a tween from the current value to `want`.
    pub fn toward<T: Animatable>(&mut self, ch: Channel<T>, want: T, duration: f32, ease: Ease) {
        want.validate();
        assert!(
            duration.is_finite() && duration >= 0.0,
            "nui-anim: duration must be finite and >= 0, got {}",
            duration
        );
        let idx = ch.raw().index as usize;
        if idx >= self.slots.len() {
            return;
        }
        if self.slots[idx].gen != ch.raw().gen {
            return;
        }
        let want_v = want.to_value();
        let (initialized, driver, driver_target, value) = {
            let slot = &self.slots[idx];
            (
                slot.initialized,
                slot.driver,
                slot.driver_target,
                slot.value,
            )
        };

        if !initialized {
            let slot = &mut self.slots[idx];
            slot.value = want_v;
            slot.initialized = true;
            slot.target = Some(want_v);
            return;
        }

        if driver.is_some() {
            if driver_target.map(|d| d.approx_eq(want_v)).unwrap_or(false) {
                return;
            }
        } else if value.approx_eq(want_v) {
            return;
        }

        if let Some(old) = driver {
            self.request_kill(old);
        }

        let id = next_tween_id();
        let spec = TweenSpec {
            channel: ch.raw(),
            object: ch.object(),
            from: Some(value),
            to: want_v,
            duration,
            delay: 0.0,
            ease,
            repeat: Repeat::default(),
            position: Position::End,
            immediate: false,
            events: EventMask::default(),
            kind: TweenKind::To,
        };
        {
            let root = self
                .timelines
                .get_mut(0)
                .and_then(|t| t.as_mut())
                .expect("nui-anim: root timeline missing");
            root.push_tween(spec, id);
        }
        let slot = &mut self.slots[idx];
        slot.driver = Some(id);
        slot.driver_target = Some(want_v);
        slot.target = Some(want_v);
    }

    // --------------------------------------------------------------- timelines

    /// The engine's root timeline (the declarative path's timeline).
    pub fn timeline(&mut self) -> &mut Timeline {
        self.timelines
            .get_mut(0)
            .and_then(|t| t.as_mut())
            .expect("nui-anim: root timeline missing")
    }

    /// Register a top-level timeline with the engine and return its id.
    pub fn add_timeline(&mut self, tl: Timeline) -> TimelineId {
        let id = tl.id;
        self.timelines.push(Some(tl));
        id
    }

    /// Look up a timeline (top-level or nested) by id.
    pub fn timeline_mut(&mut self, id: TimelineId) -> Option<&mut Timeline> {
        for tl in self.timelines.iter_mut() {
            if let Some(tl) = tl.as_mut() {
                if tl.id == id {
                    return Some(tl);
                }
                if let Some(found) = find_timeline(tl, id) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// Look up a timeline (top-level or nested) by id, immutably.
    pub fn timeline_ref(&self, id: TimelineId) -> Option<&Timeline> {
        for tl in self.timelines.iter().flatten() {
            if tl.id == id {
                return Some(tl);
            }
            if let Some(found) = find_timeline_ref(tl, id) {
                return Some(found);
            }
        }
        None
    }

    // -------------------------------------------------------------- playback

    /// Advance the engine by `dt` seconds and return the effective `dt` it
    /// actually advanced by (lag-smoothed and time-scaled).
    pub fn tick(&mut self, dt: f32) -> f32 {
        assert!(
            dt.is_finite() && dt >= 0.0,
            "nui-anim: dt must be finite and >= 0, got {}",
            dt
        );
        let lag = self.lag_smooth(dt);
        let scaled = lag * self.time_scale;
        self.pending_kills.clear();
        for i in 0..self.timelines.len() {
            let mut tl = match self.timelines[i].take() {
                Some(t) => t,
                None => continue,
            };
            if !tl.paused() {
                let dir = if tl.is_reversed() { -1.0 } else { 1.0 };
                let t = tl.time() + scaled * tl.time_scale() * dir;
                tl.set_time(if t < 0.0 { 0.0 } else { round_clock(t) });
                let rev = tl.is_reversed();
                self.evaluating = true;
                self.eval_timeline(&mut tl, rev);
                self.evaluating = false;
            }
            self.timelines[i] = Some(tl);
        }
        scaled
    }

    /// Re-evaluate every timeline at its current playhead (no time passes).
    pub fn evaluate_now(&mut self) {
        self.pending_kills.clear();
        for i in 0..self.timelines.len() {
            let mut tl = match self.timelines[i].take() {
                Some(t) => t,
                None => continue,
            };
            let rev = tl.is_reversed();
            self.evaluating = true;
            self.eval_timeline(&mut tl, rev);
            self.evaluating = false;
            self.timelines[i] = Some(tl);
        }
    }

    /// Seek a timeline and evaluate immediately.
    pub fn seek(&mut self, id: TimelineId, t: f32) {
        if let Some(tl) = self.timeline_mut(id) {
            tl.seek(t);
        }
        self.evaluate_now();
    }

    /// Global time scale. `0.5` slows everything down.
    pub fn set_time_scale(&mut self, s: f32) {
        assert!(
            s.is_finite() && s >= 0.0,
            "nui-anim: time scale must be finite and >= 0, got {}",
            s
        );
        self.time_scale = s;
    }

    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }

    /// Lag smoothing: a frame longer than `threshold` advances the clock by
    /// `adjusted_lag` instead. Passing `0.0, 0.0` disables it.
    pub fn set_lag_smoothing(&mut self, threshold: f32, adjusted_lag: f32) {
        assert!(
            threshold.is_finite() && threshold >= 0.0,
            "nui-anim: lag threshold must be finite and >= 0, got {}",
            threshold
        );
        assert!(
            adjusted_lag.is_finite() && adjusted_lag >= 0.0,
            "nui-anim: adjusted lag must be finite and >= 0, got {}",
            adjusted_lag
        );
        if threshold > 0.0 {
            assert!(
                adjusted_lag <= threshold,
                "nui-anim: adjusted lag ({}) must not exceed the lag threshold ({})",
                adjusted_lag,
                threshold
            );
        }
        self.lag_threshold = threshold;
        self.lag_adjusted = adjusted_lag;
    }

    /// True while any non-paused tween or timeline still has work: running,
    /// delayed, repeating, or a declarative target that is not yet reached.
    ///
    /// Every declarative target that is not reached yet owns a tween in the
    /// root timeline, so the timelines alone answer this question.
    pub fn is_active(&self) -> bool {
        for tl in self.timelines.iter().flatten() {
            if timeline_has_work(tl) {
                return true;
            }
        }
        false
    }

    // ----------------------------------------------------------------- events

    /// Drain the lifecycle events queued since the last drain.
    pub fn drain_events(&mut self) -> std::vec::Drain<'_, AnimEvent> {
        self.events.drain(..)
    }

    // --------------------------------------------------------------- cancelling

    /// Cancel every tween driving `channel`.
    pub fn kill(&mut self, channel: ChannelIndex) {
        let mut hits = Vec::new();
        for i in 0..self.timelines.len() {
            let mut tl = match self.timelines[i].take() {
                Some(t) => t,
                None => continue,
            };
            collect_kills_by_channel(&mut tl, channel, &mut hits);
            self.timelines[i] = Some(tl);
        }
        for hit in hits {
            let owned = self.owns_channel(hit.id, hit.channel);
            self.finish_kill(hit, owned);
        }
        // The channel is free now: no driver, no declared target.
        let idx = channel.index as usize;
        if let Some(slot) = self.slots.get_mut(idx) {
            if slot.gen == channel.gen {
                slot.driver = None;
                slot.driver_target = None;
                slot.target = None;
            }
        }
    }

    /// Cancel every tween driving a property of `obj`.
    pub fn kill_object(&mut self, obj: ObjectId) {
        let mut hits = Vec::new();
        for i in 0..self.timelines.len() {
            let mut tl = match self.timelines[i].take() {
                Some(t) => t,
                None => continue,
            };
            collect_kills_by_object(&mut tl, obj, &mut hits);
            self.timelines[i] = Some(tl);
        }
        for hit in hits {
            let owned = self.owns_channel(hit.id, hit.channel);
            self.finish_kill(hit, owned);
        }
        for slot in self.slots.iter_mut() {
            if slot.live && slot.object == obj {
                slot.driver = None;
                slot.driver_target = None;
                slot.target = None;
            }
        }
    }

    // --------------------------------------------------------------- internals

    fn lag_smooth(&self, dt: f32) -> f32 {
        if self.lag_threshold == 0.0 && self.lag_adjusted == 0.0 {
            return dt;
        }
        if dt > self.lag_threshold {
            self.lag_adjusted
        } else {
            dt
        }
    }

    fn read_value(&self, channel: ChannelIndex) -> Option<AnimValue> {
        let idx = channel.index as usize;
        let slot = self.slots.get(idx)?;
        if slot.gen != channel.gen {
            return None;
        }
        if !slot.initialized {
            return None;
        }
        Some(slot.value)
    }

    fn write_value(&mut self, channel: ChannelIndex, value: AnimValue) -> bool {
        let idx = channel.index as usize;
        match self.slots.get_mut(idx) {
            Some(slot) if slot.gen == channel.gen => {
                slot.value = value;
                slot.initialized = true;
                true
            }
            _ => false,
        }
    }

    /// Take ownership of a channel for `tw`, killing whatever drove it before.
    fn claim(&mut self, tw: &Tween) {
        let idx = tw.channel.index as usize;
        let old = match self.slots.get(idx) {
            Some(slot) if slot.gen == tw.channel.gen => slot.driver,
            _ => None,
        };
        if let Some(old) = old {
            if old != tw.id {
                // A competing driver takes over: the declared target of the
                // channel is no longer being pursued.
                self.request_kill(old);
                let slot = &mut self.slots[idx];
                slot.target = None;
            }
        }
        if let Some(slot) = self.slots.get_mut(idx) {
            if slot.gen == tw.channel.gen {
                slot.driver = Some(tw.id);
                slot.driver_target = Some(tw.to);
            }
        }
    }

    /// Does `id` currently drive `ch`?
    fn owns_channel(&self, id: TweenId, ch: ChannelIndex) -> bool {
        match self.slots.get(ch.index as usize) {
            Some(slot) => slot.gen == ch.gen && slot.driver == Some(id),
            None => false,
        }
    }

    /// The channel `id` currently drives, if any.
    fn driver_channel(&self, id: TweenId) -> Option<ChannelIndex> {
        self.slots
            .iter()
            .enumerate()
            .find(|(_, slot)| slot.driver == Some(id))
            .map(|(i, slot)| slot.index(i as u32))
    }

    /// Clear the driver slot if it belongs to `id` — a completion, not an
    /// interruption, so no event is emitted.
    fn release_driver(&mut self, id: TweenId) {
        for slot in self.slots.iter_mut() {
            if slot.driver == Some(id) {
                slot.driver = None;
                slot.driver_target = None;
                slot.target = None;
                break;
            }
        }
    }

    /// Release the driver slot of a killed tween and report the interruption,
    /// unless the tween masked the event out.
    fn finish_kill(&mut self, hit: KillHit, owned: bool) {
        if self.owns_channel(hit.id, hit.channel) {
            let idx = hit.channel.index as usize;
            if let Some(slot) = self.slots.get_mut(idx) {
                slot.driver = None;
                slot.driver_target = None;
            }
        }
        if owned && hit.mask.contains(EventMask::INTERRUPTED) {
            self.events.push(AnimEvent::Interrupted {
                channel: hit.channel,
                tween: hit.id,
            });
        }
    }

    /// Kill a tween wherever it lives in the engine's timeline tree.
    ///
    /// A tween in the timeline that is currently under evaluation is not
    /// reachable from `timelines` — the kill is deferred to the next sweep,
    /// which applies it before the timeline is evaluated any further.
    fn request_kill(&mut self, id: TweenId) -> bool {
        let mut hits = Vec::new();
        for i in 0..self.timelines.len() {
            let mut tl = match self.timelines[i].take() {
                Some(t) => t,
                None => continue,
            };
            collect_kills_by_id(&mut tl, id, &mut hits);
            self.timelines[i] = Some(tl);
        }
        if hits.is_empty() {
            if self.evaluating {
                let owned = self.driver_channel(id).is_some();
                self.pending_kills.push((id, owned));
            }
            return false;
        }
        for hit in hits {
            let owned = self.owns_channel(hit.id, hit.channel);
            self.finish_kill(hit, owned);
        }
        true
    }

    /// Apply the kills that were deferred while a timeline was under
    /// evaluation. The tween is found in the subtree that is being evaluated.
    fn sweep_pending_kills(&mut self, tl: &mut Timeline) {
        if self.pending_kills.is_empty() {
            return;
        }
        let pending = core::mem::take(&mut self.pending_kills);
        let mut remaining = Vec::new();
        for (id, owned) in pending {
            let mut hits = Vec::new();
            collect_kills_by_id(tl, id, &mut hits);
            if hits.is_empty() {
                remaining.push((id, owned));
                continue;
            }
            for hit in hits {
                self.finish_kill(hit, owned);
            }
        }
        self.pending_kills.extend(remaining);
    }

    fn eval_timeline(&mut self, tl: &mut Timeline, reversed: bool) -> bool {
        let parent_time = tl.time();
        let mut active = false;

        let mut i = 0;
        while i < tl.children_mut().len() {
            let child_start = tl.children()[i].start();
            match &mut tl.children_mut()[i] {
                Child::Tween { tween, .. } => {
                    if self.eval_tween(tween, parent_time, reversed) {
                        active = true;
                    }
                }
                Child::Timeline { tl: child, .. } => {
                    let scaled = (parent_time - child_start) * child.time_scale();
                    let limit = child.duration();
                    let t = if scaled.is_nan() {
                        0.0
                    } else {
                        scaled.clamp(0.0, limit)
                    };
                    child.set_time(t);
                    if self.eval_timeline(child, reversed) {
                        active = true;
                    }
                }
            }
            self.sweep_pending_kills(tl);
            i += 1;
        }

        self.sweep_pending_kills(tl);

        if tl.auto_remove_children() {
            tl.children_mut().retain(|c| !c.is_done());
        }

        let dur = tl.duration();
        if !tl.is_root()
            && !tl.paused()
            && !reversed
            && dur > 0.0
            && dur.is_finite()
            && parent_time >= dur
            && !tl.completed()
        {
            tl.set_completed(true);
            self.events.push(AnimEvent::TimelineCompleted {
                timeline: tl.id,
            });
        }
        if !tl.is_root() && reversed && parent_time <= 0.0 && !tl.completed() {
            tl.set_completed(true);
            self.events.push(AnimEvent::TimelineCompleted {
                timeline: tl.id,
            });
        }

        active
    }

    fn eval_tween(&mut self, tw: &mut Tween, parent_time: f32, reversed: bool) -> bool {
        if tw.state == TweenState::Killed {
            if !tw.interrupted {
                tw.interrupted = true;
                if tw.events.contains(EventMask::INTERRUPTED)
                    && self.owns_channel(tw.id, tw.channel)
                {
                    self.events.push(AnimEvent::Interrupted {
                        channel: tw.channel,
                        tween: tw.id,
                    });
                }
            }
            self.release_driver(tw.id);
            return false;
        }
        if tw.state == TweenState::Completed {
            return false;
        }

        let local = parent_time - tw.start;
        let elapsed = round_clock(local - tw.delay);

        if reversed && elapsed <= 0.0 {
            // The playhead ran back past this tween: unwind the channel to the
            // value the tween started from and finish the tween.
            if tw.from.is_some() || tw.captured.is_some() {
                let v = tw.from_value();
                self.write_value(tw.channel, v);
            }
            tw.state = TweenState::Completed;
            self.release_driver(tw.id);
            if tw.events.contains(EventMask::COMPLETED) {
                self.events.push(AnimEvent::Completed {
                    channel: tw.channel,
                    tween: tw.id,
                });
            }
            return false;
        }

        if elapsed < 0.0 {
            // Not started yet — still pending work.
            if tw.immediate && tw.kind == TweenKind::To && tw.captured.is_none() {
                let v = self
                    .read_value(tw.channel)
                    .unwrap_or_else(|| tw.to.kind().zero());
                tw.captured = Some(v);
                self.write_value(tw.channel, v);
            }
            return true;
        }

        if tw.state == TweenState::Pending {
            tw.state = TweenState::Running;
            if tw.captured.is_none() {
                let v = self
                    .read_value(tw.channel)
                    .unwrap_or_else(|| tw.to.kind().zero());
                tw.captured = Some(v);
            }
            self.claim(tw);
            if tw.events.contains(EventMask::STARTED) {
                self.events.push(AnimEvent::Started {
                    channel: tw.channel,
                    tween: tw.id,
                });
            }
        }

        let from = tw.from_value();
        let to = tw.to;
        let iterations = tw.repeat.iterations();
        let infinite = iterations == i32::MAX;
        let duration = tw.duration;

        let (value, completed) = if duration <= 0.0 {
            // Zero duration: snap to the exact end value.
            (to, !infinite)
        } else {
            let cycle = duration + tw.repeat.repeat_delay;
            let mut idx = if cycle > 0.0 {
                (elapsed / cycle).floor() as i32
            } else {
                0
            };
            if idx > iterations - 1 {
                idx = iterations - 1;
            }
            if idx < 0 {
                idx = 0;
            }
            let within = elapsed - (idx as f32) * cycle;
            let p = (within / duration).clamp(0.0, 1.0);
            let yoyo = tw.repeat.yoyo && (idx % 2 == 1);
            let (a, b) = if yoyo { (to, from) } else { (from, to) };
            let v = if p >= 1.0 { b } else { a.lerp(b, tw.ease.apply(p)) };
            (v, !infinite && elapsed >= tw.animation_span())
        };

        if completed {
            let end = if tw.repeat.yoyo && ((iterations - 1) % 2 == 1) {
                from
            } else {
                to
            };
            self.write_value(tw.channel, end);
            tw.state = TweenState::Completed;
            self.release_driver(tw.id);
            if tw.events.contains(EventMask::COMPLETED) {
                self.events.push(AnimEvent::Completed {
                    channel: tw.channel,
                    tween: tw.id,
                });
            }
            return false;
        }

        self.write_value(tw.channel, value);
        true
    }
}

impl Default for AnimEngine {
    fn default() -> Self {
        AnimEngine::new()
    }
}

/// Timeline clocks are accumulated `f32`s; without rounding they drift a few
/// ULPs per frame and a child placed at an exact time (`Absolute(0.5)`) would
/// start a hair late or early. A microsecond is far below one frame.
fn round_clock(t: f32) -> f32 {
    (t * 1e6).round() / 1e6
}

fn timeline_has_work(tl: &Timeline) -> bool {
    if tl.paused() {
        return false;
    }
    for c in tl.children() {
        match c {
            Child::Tween { tween, .. } => {
                if !tween.is_finished() {
                    return true;
                }
            }
            Child::Timeline { tl, .. } => {
                if timeline_has_work(tl) {
                    return true;
                }
            }
        }
    }
    false
}

/// Mark the tween with `id` as killed in this subtree and collect what the
/// caller needs to report the interruption.
fn collect_kills_by_id(tl: &mut Timeline, id: TweenId, hits: &mut Vec<KillHit>) {
    for c in tl.children_mut() {
        match c {
            Child::Tween { tween, .. } => {
                if tween.id == id {
                    tween.state = TweenState::Killed;
                    if !tween.interrupted {
                        tween.interrupted = true;
                        hits.push(KillHit {
                            id: tween.id,
                            channel: tween.channel,
                            mask: tween.events,
                        });
                    }
                }
            }
            Child::Timeline { tl, .. } => collect_kills_by_id(tl, id, hits),
        }
    }
}

/// Mark every tween driving `channel` as killed in this subtree.
fn collect_kills_by_channel(tl: &mut Timeline, channel: ChannelIndex, hits: &mut Vec<KillHit>) {
    for c in tl.children_mut() {
        match c {
            Child::Tween { tween, .. } => {
                if tween.channel == channel {
                    tween.state = TweenState::Killed;
                    if !tween.interrupted {
                        tween.interrupted = true;
                        hits.push(KillHit {
                            id: tween.id,
                            channel: tween.channel,
                            mask: tween.events,
                        });
                    }
                }
            }
            Child::Timeline { tl, .. } => collect_kills_by_channel(tl, channel, hits),
        }
    }
}

/// Mark every tween driving a property of `obj` as killed in this subtree.
fn collect_kills_by_object(tl: &mut Timeline, obj: ObjectId, hits: &mut Vec<KillHit>) {
    for c in tl.children_mut() {
        match c {
            Child::Tween { tween, .. } => {
                if tween.object == obj {
                    tween.state = TweenState::Killed;
                    if !tween.interrupted {
                        tween.interrupted = true;
                        hits.push(KillHit {
                            id: tween.id,
                            channel: tween.channel,
                            mask: tween.events,
                        });
                    }
                }
            }
            Child::Timeline { tl, .. } => collect_kills_by_object(tl, obj, hits),
        }
    }
}

fn find_timeline(tl: &mut Timeline, id: TimelineId) -> Option<&mut Timeline> {
    for c in tl.children_mut() {
        if let Child::Timeline { tl: child, .. } = c {
            if child.id == id {
                return Some(child);
            }
            if let Some(found) = find_timeline(child, id) {
                return Some(found);
            }
        }
    }
    None
}

fn find_timeline_ref(tl: &Timeline, id: TimelineId) -> Option<&Timeline> {
    for c in tl.children() {
        if let Child::Timeline { tl: child, .. } = c {
            if child.id == id {
                return Some(child);
            }
            if let Some(found) = find_timeline_ref(child, id) {
                return Some(found);
            }
        }
    }
    None
}
