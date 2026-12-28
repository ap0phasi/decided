#![forbid(unsafe_code)]
//! Core library for Decided values with checkable wiki notes.
//!
//! This crate provides the transparent [`Decided<T>`](Decided) and
//! [`Open<T>`](Open) value carriers plus the `decided!`, `open!`, and `derive!`
//! macros. Downstream workstreams extend the module entry points declared here
//! with the wiki parser, graph validation, DuckDB execution, acceptance locks,
//! status computation, ledger output, manifest generation, and Beads runner.

pub mod value;

pub use decided_macros::{decided, derive, open};
pub use value::{Decided, Open};

// Stable module entry points reserved for the remaining workstreams.
pub mod beads;
pub mod db;
pub mod graph;
pub mod ledger;
pub mod lock;
pub mod manifest;
pub mod scan;
pub mod status;
pub mod wiki;
