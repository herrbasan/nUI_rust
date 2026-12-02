//! Lifecycle events drained by the host (§7).

use crate::timeline::{TimelineId, TweenId};
use crate::value::ChannelIndex;

/// Which lifecycle events a tween wants to report.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EventMask(u8);

impl EventMask {
    pub const NONE: EventMask = EventMask(0);
    pub const STARTED: EventMask = EventMask(1 << 0);
    pub const COMPLETED: EventMask = EventMask(1 << 1);
    pub const INTERRUPTED: EventMask = EventMask(1 << 2);
    pub const ALL: EventMask = EventMask((1 << 0) | (1 << 1) | (1 << 2));

    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Does this mask include every bit of `other`?
    pub fn contains(self, other: EventMask) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn union(self, other: EventMask) -> EventMask {
        EventMask(self.0 | other.0)
    }
}

impl Default for EventMask {
    fn default() -> Self {
        EventMask::ALL
    }
}

/// A lifecycle event emitted by the engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnimEvent {
    Started {
        channel: ChannelIndex,
        tween: TweenId,
    },
    Completed {
        channel: ChannelIndex,
        tween: TweenId,
    },
    Interrupted {
        channel: ChannelIndex,
        tween: TweenId,
    },
    TimelineCompleted {
        timeline: TimelineId,
    },
}
