//! Standalone Org card engine. Each invocation owns one immutable working snapshot.
pub type Result<T> = anyhow::Result<T>;
pub mod activity;
pub mod allocator;
pub mod app;
pub mod cli;
pub mod clock_window;
pub mod command_context;
pub mod commands;
pub mod coordination;
pub mod display;
pub mod git;
pub mod lifecycle;
pub mod model;
pub mod org;
pub mod output;
#[cfg(feature = "socket-viewer")]
mod output_socket;
pub mod overview;
pub mod packet;
pub mod project;
pub mod provenance;
pub mod provider;
pub mod provider_fuse;
pub mod provider_socket;
mod provider_watch;
pub mod related;
pub mod scheduling;
pub mod store;
