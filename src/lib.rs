#![forbid(unsafe_code)]

#[macro_use]
mod say;

pub mod campaign;
pub mod care;
pub mod cart;
pub mod catch;
pub mod charts;
pub mod client;
pub mod control;
pub mod ecruteak;
pub mod egg;
pub mod episode;
pub mod errand;
pub mod eval;
pub mod fanout;
pub mod flash;
pub mod game;
pub mod goldenrod;
pub mod grind;
pub mod handoff;
pub mod hunt;
pub mod journey;
pub mod ledger;
pub mod local_model;
pub mod observation;
pub mod printable;
pub mod probe;
pub mod prompt;
pub mod proof;
pub mod protocol;
pub mod puzzle;
pub mod reach;
pub mod replay;
pub mod road;
pub mod rod;
pub mod routine;
pub mod run_proof;
pub mod search;
pub mod session;
pub mod shiny_hold;
pub mod skill;
pub mod stats;
pub mod story;
pub mod stuck;
pub mod takeover;
#[cfg(test)]
mod testkit;
pub mod tree;
pub mod walk;
pub mod wall;
pub mod wild;
pub mod world;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
