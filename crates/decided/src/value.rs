//! Transparent value carriers for decided and open decisions.

use serde::{Deserialize, Serialize};

/// A value that has been chosen and is backed by a decision note.
///
/// `Decided<T>` is a transparent carrier: the payload is available through the
/// public [`value`](Decided::value) field and the helper constructors and
/// conversions below. It serializes as the wrapped value so manifest output can
/// record values without a wrapper envelope.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
#[repr(transparent)]
pub struct Decided<T> {
    /// The chosen value.
    pub value: T,
}

impl<T> Decided<T> {
    /// Wrap a chosen value.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self { value }
    }

    /// Alias for [`Decided::new`] for call sites that read more naturally as
    /// converting a value into a decided value.
    #[must_use]
    pub const fn from_value(value: T) -> Self {
        Self::new(value)
    }

    /// Borrow the wrapped value.
    #[must_use]
    pub const fn as_value(&self) -> &T {
        &self.value
    }

    /// Mutably borrow the wrapped value.
    pub fn as_mut_value(&mut self) -> &mut T {
        &mut self.value
    }

    /// Unwrap the chosen value.
    #[must_use]
    pub fn into_value(self) -> T {
        self.value
    }

    /// Unwrap the chosen value. Alias for [`Decided::into_value`].
    #[must_use]
    pub fn into_inner(self) -> T {
        self.value
    }
}

impl<T> From<T> for Decided<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> AsRef<T> for Decided<T> {
    fn as_ref(&self) -> &T {
        &self.value
    }
}

impl<T> AsMut<T> for Decided<T> {
    fn as_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

/// An assumed value for an open decision whose real value is not decided yet.
///
/// `Open<T>` has the same transparent value-carrier shape as [`Decided<T>`] so
/// downstream code can compute with the assumption. Consumers that need to
/// distinguish provisional work can accept `Open<T>` explicitly or use the
/// status computation over recorded call sites.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
#[repr(transparent)]
pub struct Open<T> {
    /// The assumed value used until the decision is closed.
    pub value: T,
}

impl<T> Open<T> {
    /// Wrap an assumed value for an open decision.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self { value }
    }

    /// Construct an open decision using the `assume` vocabulary from the wiki
    /// syntax.
    #[must_use]
    pub const fn assume(value: T) -> Self {
        Self::new(value)
    }

    /// Borrow the assumed value.
    #[must_use]
    pub const fn as_value(&self) -> &T {
        &self.value
    }

    /// Mutably borrow the assumed value.
    pub fn as_mut_value(&mut self) -> &mut T {
        &mut self.value
    }

    /// Unwrap the assumed value.
    #[must_use]
    pub fn into_value(self) -> T {
        self.value
    }

    /// Unwrap the assumed value. Alias for [`Open::into_value`].
    #[must_use]
    pub fn into_inner(self) -> T {
        self.value
    }

    /// Close this assumed decision into a decided value.
    #[must_use]
    pub fn decide(self) -> Decided<T> {
        Decided::new(self.value)
    }
}

impl<T> From<T> for Open<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> From<Open<T>> for Decided<T> {
    fn from(value: Open<T>) -> Self {
        Decided::new(value.value)
    }
}

impl<T> AsRef<T> for Open<T> {
    fn as_ref(&self) -> &T {
        &self.value
    }
}

impl<T> AsMut<T> for Open<T> {
    fn as_mut(&mut self) -> &mut T {
        &mut self.value
    }
}
