#![forbid(unsafe_code)]
pub mod ai;
#[cfg(feature = "avatar")]
pub mod avatar;
pub mod config;
pub mod issues;
pub mod merge_requests;
pub mod net;
pub mod notifications;
pub mod policy;
pub mod profile;
pub mod references;
pub mod refs;
pub mod telegram;
pub mod webhooks;
pub mod wiki;

pub fn init_logging() {
    tracing_subscriber::fmt().json().with_target(false).init();
}
