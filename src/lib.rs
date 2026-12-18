#![forbid(unsafe_code)]

pub mod client;
pub mod control;
pub mod errand;
pub mod game;
pub mod grind;
pub mod handoff;
pub mod hunt;
pub mod observation;
pub mod probe;
pub mod protocol;
pub mod routine;
pub mod search;
pub mod session;
pub mod walk;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
