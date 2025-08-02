// ABOUTME: Main entry point for the Nomi message synchronization tool
// ABOUTME: Provides CLI interface for syncing messages from Nomi.ai to encrypted PostgreSQL with Google Drive backup

mod config;
mod nomi;
mod database;
mod storage;
mod sync;
mod cli;
mod logging;
mod error;
mod integration;

use cli::{CliArgs, execute_command};
use logging::{LoggingConfig, init_logging};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Parse command line arguments first
    let args = CliArgs::parse_args();
    
    // Execute the appropriate command (logging will be initialized inside execute_command)
    if let Err(e) = execute_command(args).await {
        eprintln!("ERROR nomi_tools: Command execution failed, error: {:#}", e);
        std::process::exit(1);
    }
    
    Ok(())
}
