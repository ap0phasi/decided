#![forbid(unsafe_code)]
//! Core library for Decided values with checkable wiki notes.
//!
//! This crate provides the transparent [`Decided<T>`](Decided) and
//! [`Open<T>`](Open) value carriers plus the `decided!`, `open!`, and `derive!`
//! macros, along with the wiki parser, graph validation, DuckDB execution,
//! acceptance locks, proof locks and input hashing, status computation, ledger output, manifest generation,
//! and Beads runner.

pub mod admissible;
pub mod value;

pub use admissible::Admissible;
pub use decided_macros::{decided, derive, open};
pub use value::{Decided, Open};

// Core module entry points.
pub mod artifact;
pub mod beads;
pub mod db;
pub mod graph;
pub mod ledger;
pub mod lock;
pub mod manifest;
pub mod proof;
pub mod scan;
pub mod status;
pub mod wiki;
