//! Core library for phineas: finding what neurons inside an open-source LLM do,
//! and testing it by switching them off.
//!
//! **Status: early experiment.** This crate can load Qwen2 models, run them on
//! the CPU and record their MLP neurons. [`ablation`] and [`statistics`] contain
//! no code yet.
//!
//! This crate never depends on the command-line tool or on any user interface.
//!
//! # Threads
//!
//! Matrix multiplication uses the number of threads in the `RAYON_NUM_THREADS`
//! environment variable, or one per physical core if it is not set. Set it before
//! the program starts.

pub mod ablation;
mod device;
mod error;
pub mod model;
pub mod recording;
pub mod statistics;

pub use error::{Error, Result};
