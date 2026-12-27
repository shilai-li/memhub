//! memhub: view, lint, edit and version every coding agent's global memory
//! entries across machines, safely.

pub mod adapters;
pub mod cli;
pub mod config;
pub mod core;
pub mod error;
pub mod hindsight;
pub mod history;
pub mod hosts;
pub mod lint;
pub mod model;
pub mod ops;
pub mod paths;
pub mod server;
pub mod writer;
