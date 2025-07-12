// ABOUTME: Command-line interface with multiple commands and argument parsing
// ABOUTME: Provides user-friendly CLI with sync, daemon, backup, stats, and export commands

pub mod commands;
pub mod args;
pub mod output;
pub mod daemon;
pub mod sync;
pub mod stats;

pub use commands::*;
pub use args::*;