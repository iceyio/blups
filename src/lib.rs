pub mod auth;
pub mod config;
pub mod docker;
pub mod model;
pub mod notify;
pub mod project;
pub mod readings;
pub mod rules;
pub mod runner;
pub mod speed;
pub mod store;
pub mod tails;
pub mod web;
pub mod world;

/// unix ms
pub type Ms = i64;

pub fn now() -> Ms {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |since| since.as_millis() as Ms)
}
