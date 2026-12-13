#![forbid(unsafe_code)]
pub mod config;
pub mod policy;
pub mod profile;
pub mod refs;

pub fn init_logging() {
    tracing_subscriber::fmt().json().with_target(false).init();
}
