//! Typed animation values, property identity and channel handles.

use core::marker::PhantomData;

/// A value the engine can interpolate between.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum AnimValue {
    Num(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Rgba([u8; 4]),
}

/// The payload type carried by an [`AnimValue`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ValueKind {
    Num,
    Vec2,
    Vec3,
    Vec4,
    Rgba,
}

impl ValueKind {
    pub fn of(v: &AnimValue) -> ValueKind {
        match v {
            AnimValue::Num(_) => ValueKind::Num,
            AnimValue::Vec2(_) => ValueKind::Vec2,
            AnimValue::Vec3(_) => ValueKind::Vec3,
            AnimValue::Vec4(_) => ValueKind::Vec4,
            AnimValue::Rgba(_) => ValueKind::Rgba,
        }
    }

    /// The zero value of this kind — what a channel holds before anything ever
    /// wrote to it.
    pub fn zero(self) -> AnimValue {
        match self {
            ValueKind::Num => AnimValue::Num(0.0),
            ValueKind::Vec2 => AnimValue::Vec2([0.0; 2]),
            ValueKind::Vec3 => AnimValue::Vec3([0.0; 3]),
            ValueKind::Vec4 => AnimValue::Vec4([0.0; 4]),
            ValueKind::Rgba => AnimValue::Rgba([0, 0, 0, 0]),
        }
    }
}

/// Absolute tolerance used when comparing animated values (§5.1 rule 7).
pub const VALUE_EPSILON: f32 = 1e-4;

impl AnimValue {
    pub fn kind(&self) -> ValueKind {
        ValueKind::of(self)
    }

    /// Interpolate `self` -> `other` at `t`.
    ///
    /// `Rgba` interpolates RGB in linear light (IEC 61966-2-1 sRGB transfer)
    /// and alpha linearly.
    pub fn lerp(self, other: AnimValue, t: f32) -> AnimValue {
        match (self, other) {
            (AnimValue::Num(a), AnimValue::Num(b)) => AnimValue::Num(a + (b - a) * t),
            (AnimValue::Vec2(a), AnimValue::Vec2(b)) => AnimValue::Vec2([
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
            ]),
            (AnimValue::Vec3(a), AnimValue::Vec3(b)) => AnimValue::Vec3([
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ]),
            (AnimValue::Vec4(a), AnimValue::Vec4(b)) => AnimValue::Vec4([
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
                a[3] + (b[3] - a[3]) * t,
            ]),
            (AnimValue::Rgba(a), AnimValue::Rgba(b)) => AnimValue::Rgba(lerp_rgba(a, b, t)),
            _ => unreachable!("nui-anim: mismatched AnimValue kinds in lerp"),
        }
    }

    /// Absolute-tolerance comparison for floats, exact for byte colours.
    pub fn approx_eq(self, other: AnimValue) -> bool {
        match (self, other) {
            (AnimValue::Num(a), AnimValue::Num(b)) => (a - b).abs() <= VALUE_EPSILON,
            (AnimValue::Vec2(a), AnimValue::Vec2(b)) => {
                (a[0] - b[0]).abs() <= VALUE_EPSILON && (a[1] - b[1]).abs() <= VALUE_EPSILON
            }
            (AnimValue::Vec3(a), AnimValue::Vec3(b)) => {
                (a[0] - b[0]).abs() <= VALUE_EPSILON
                    && (a[1] - b[1]).abs() <= VALUE_EPSILON
                    && (a[2] - b[2]).abs() <= VALUE_EPSILON
            }
            (AnimValue::Vec4(a), AnimValue::Vec4(b)) => {
                (a[0] - b[0]).abs() <= VALUE_EPSILON
                    && (a[1] - b[1]).abs() <= VALUE_EPSILON
                    && (a[2] - b[2]).abs() <= VALUE_EPSILON
                    && (a[3] - b[3]).abs() <= VALUE_EPSILON
            }
            (AnimValue::Rgba(a), AnimValue::Rgba(b)) => a == b,
            _ => false,
        }
    }
}

/// Decode an sRGB byte to linear light (IEC 61966-2-1).
pub fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Encode a linear-light value to an sRGB byte.
pub fn linear_to_srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let mut out = [0u8; 4];
    for i in 0..3 {
        let la = srgb_to_linear(a[i]);
        let lb = srgb_to_linear(b[i]);
        out[i] = linear_to_srgb(la + (lb - la) * t);
    }
    let af = a[3] as f32;
    let bf = b[3] as f32;
    out[3] = (af + (bf - af) * t).round().clamp(0.0, 255.0) as u8;
    out
}

/// A value type the engine can animate.
///
/// Implementors own the type contract: a tween on one property can only ever
/// be given a value of that property's type.
pub trait Animatable: Copy {
    fn to_value(self) -> AnimValue;
    fn from_value(v: AnimValue) -> Option<Self>;

    /// The value kind this type occupies — used to reject a second, different
    /// type interned for the same `(ObjectId, PropId)`.
    fn kind() -> ValueKind;

    /// Reject values the engine cannot interpolate (non-finite floats).
    /// Non-finite input is a programming error, never runtime variance.
    fn validate(self) {}
}

impl Animatable for f32 {
    fn to_value(self) -> AnimValue {
        AnimValue::Num(self)
    }
    fn from_value(v: AnimValue) -> Option<Self> {
        match v {
            AnimValue::Num(x) => Some(x),
            _ => None,
        }
    }
    fn kind() -> ValueKind {
        ValueKind::Num
    }
    fn validate(self) {
        assert!(
            self.is_finite(),
            "nui-anim: non-finite f32 animation value ({})",
            self
        );
    }
}

macro_rules! impl_float_vec {
    ($n:expr, $variant:ident, $kind:ident) => {
        impl Animatable for [f32; $n] {
            fn to_value(self) -> AnimValue {
                AnimValue::$variant(self)
            }
            fn from_value(v: AnimValue) -> Option<Self> {
                match v {
                    AnimValue::$variant(x) => Some(x),
                    _ => None,
                }
            }
            fn kind() -> ValueKind {
                ValueKind::$kind
            }
            fn validate(self) {
                for (i, c) in self.iter().enumerate() {
                    assert!(
                        c.is_finite(),
                        "nui-anim: non-finite component {} of animation value {:?}",
                        i,
                        self
                    );
                }
            }
        }
    };
}

impl_float_vec!(2, Vec2, Vec2);
impl_float_vec!(3, Vec3, Vec3);
impl_float_vec!(4, Vec4, Vec4);

impl Animatable for [u8; 4] {
    fn to_value(self) -> AnimValue {
        AnimValue::Rgba(self)
    }
    fn from_value(v: AnimValue) -> Option<Self> {
        match v {
            AnimValue::Rgba(x) => Some(x),
            _ => None,
        }
    }
    fn kind() -> ValueKind {
        ValueKind::Rgba
    }
}

/// The animated thing: a widget, a plot series, an audio voice.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ObjectId(pub u32);

/// The property within an object.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PropId(pub u32);

/// A typed property identifier owned by the application.
///
/// The type parameter is what makes a channel type-safe: `Prop<f32>` and
/// `Prop<[f32; 4]>` are different properties even at the same numeric id.
pub struct Prop<T> {
    id: u32,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Prop<T> {
    pub const fn new(id: u32) -> Self {
        Prop {
            id,
            _marker: PhantomData,
        }
    }

    pub const fn id(&self) -> PropId {
        PropId(self.id)
    }
}

impl<T> Clone for Prop<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Prop<T> {}
impl<T> PartialEq for Prop<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl<T> Eq for Prop<T> {}
impl<T> core::fmt::Debug for Prop<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Prop").field("id", &self.id).finish()
    }
}

/// A generation-checked slot handle: which slot, and which generation of it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ChannelIndex {
    pub index: u32,
    pub gen: u32,
}

impl ChannelIndex {
    pub const fn new(index: u32, gen: u32) -> Self {
        ChannelIndex { index, gen }
    }

    /// The index and generation packed into one integer.
    pub const fn packed(self) -> u64 {
        ((self.gen as u64) << 32) | (self.index as u64)
    }
}

/// A typed handle to one animated property of one object.
pub struct Channel<T> {
    index: ChannelIndex,
    object: ObjectId,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Channel<T> {
    pub(crate) fn new(index: ChannelIndex, object: ObjectId) -> Self {
        Channel {
            index,
            object,
            _marker: PhantomData,
        }
    }

    /// The raw, untyped handle (index + generation).
    pub fn raw(&self) -> ChannelIndex {
        self.index
    }

    /// The raw, untyped handle (index + generation).
    pub fn index(&self) -> ChannelIndex {
        self.index
    }

    /// The object this channel belongs to.
    pub fn object(&self) -> ObjectId {
        self.object
    }
}

impl<T> Clone for Channel<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Channel<T> {}
impl<T> PartialEq for Channel<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}
impl<T> Eq for Channel<T> {}
impl<T> core::fmt::Debug for Channel<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Channel")
            .field("index", &self.index.index)
            .field("gen", &self.index.gen)
            .field("object", &self.object)
            .finish()
    }
}

impl<T> PartialEq<ChannelIndex> for Channel<T> {
    fn eq(&self, other: &ChannelIndex) -> bool {
        self.index == *other
    }
}

impl<T> PartialEq<Channel<T>> for ChannelIndex {
    fn eq(&self, other: &Channel<T>) -> bool {
        *self == other.index
    }
}
