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
    // Initialize logging system with default configuration
    // CLI args may override this later
    let default_logging_config = LoggingConfig::default();
    if let Err(e) = init_logging(&default_logging_config) {
        eprintln!("Failed to initialize logging: {}", e);
        // Continue without logging rather than fail completely
    }
    
    tracing::info!("Nomi message sync tool starting");
    
    // Parse command line arguments
    let args = CliArgs::parse_args();
    
    // Execute the appropriate command
    if let Err(e) = execute_command(args).await {
        tracing::error!(error = %e, "Command execution failed");
        eprintln!("Error: {:#}", e);
        std::process::exit(1);
    }
    
    tracing::info!("Nomi message sync tool completed successfully");
    Ok(())
}
