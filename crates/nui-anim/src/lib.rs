//! `nui-anim` — a general-purpose, zero-dependency animation engine.
//!
//! The engine owns no clock: the host drives it with [`AnimEngine::tick`],
//! and rendering *reads* values. That fixes the two structural bugs of the
//! old pull-based animation model: a widget that is not drawn still advances,
//! and a widget drawn twice in one frame advances once.
//!
//! ```
//! use nui_anim::{AnimEngine, Ease, ObjectId};
//!
//! let mut eng = AnimEngine::new();
//! let ch = eng.channel(ObjectId(1), nui_anim::Prop::<f32>::new(1));
//! eng.timeline().to(ch, 1.0).duration(0.2).ease(Ease::linear());
//! eng.tick(0.1);
//! assert_eq!(eng.value(ch), Some(0.5));
//! ```

mod ease;
mod engine;
mod events;
mod timeline;
mod value;

#[cfg(test)]
mod tests;

pub use ease::{Dir, Ease, EaseBuilder};
pub use engine::AnimEngine;
pub use events::{AnimEvent, EventMask};
pub use timeline::{
    next_timeline_id, next_tween_id, Position, Repeat, Timeline, TimelineBuilder, TimelineId,
    Tween, TweenBuilder, TweenId,
};
pub use value::{
    linear_to_srgb, srgb_to_linear, Animatable, AnimValue, Channel, ChannelIndex, ObjectId,
    Prop, PropId, ValueKind, VALUE_EPSILON,
};
