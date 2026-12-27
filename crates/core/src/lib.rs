//! Domain and ports of Hazelrod. This crate knows nothing about any search
//! engine, model server or cloud provider.

pub mod document;
pub mod engine;
pub mod error;
pub mod eval;
pub mod fusion;
pub mod model;
pub mod ports;

pub use error::{Error, Result};
