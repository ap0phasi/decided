//! Admissible numeric ranges declared on unit types.

/// A numeric unit type with an admissible input range.
///
/// Proof harnesses quantify over `[MIN, MAX]` and `wiki check` validates
/// manifest values against the same bounds, so call sites never restate range
/// limits.
pub trait Admissible {
    /// Inclusive lower bound of the admissible range.
    const MIN: f64;
    /// Inclusive upper bound of the admissible range.
    const MAX: f64;
}
