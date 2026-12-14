#![forbid(unsafe_code)]
//! `bigit-runner`: the BiGit CI runner (CI_SPEC.md §5–§6).

pub mod agent;
pub mod archive;
pub mod client;
pub mod config;
pub mod executor;
pub mod helper;
pub mod job;
pub mod mask;
pub mod metrics;
pub mod protocol;
pub mod runner;
pub mod script;
pub mod secret;
pub mod trace;
