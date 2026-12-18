//! Library surface for the Noda Q1 benchmark harness and headless tooling.
//!
//! The application binary keeps its own entry point in `main.rs`; both targets
//! compile the same modules so CI can measure the real graph evaluator.

pub mod app;
pub mod crash;
pub mod engine;
pub mod gpu;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod model;
pub mod ofx;
pub mod script;
pub mod ui;
pub mod update;
pub mod util;
