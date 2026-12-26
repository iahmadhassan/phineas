//! Core library for phineas: finding what neurons inside an open-source LLM do,
//! and testing it by switching them off.
//!
//! **Status: early experiment.** Only the error type exists. The other modules
//! describe what they will hold and contain no code yet.
//!
//! This crate never depends on the command-line tool or on any user interface.

pub mod ablation;
mod error;
pub mod model;
pub mod recording;
pub mod statistics;

pub use error::{Error, Result};
