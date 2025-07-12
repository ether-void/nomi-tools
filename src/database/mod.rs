// ABOUTME: Database operations module for PostgreSQL with encryption support
// ABOUTME: Handles connections, schema migrations, and encrypted message storage

use thiserror::Error;

pub mod connection;
pub mod schema;
pub mod encryption;
pub mod repository;

/// Database-specific errors
#[derive(Debug, Error)]
pub enum DatabaseError {
    #[error("Database connection failed: {message}")]
    ConnectionFailed { message: String },
    
    #[error("Query execution failed: {message}")]
    QueryFailed { message: String },
    
    #[error("Transaction failed: {message}")]
    TransactionFailed { message: String },
    
    #[error("Migration failed: {message}")]
    MigrationFailed { message: String },
    
    #[error("Encryption error: {message}")]
    EncryptionError { message: String },
    
    #[error("Configuration error: {message}")]
    ConfigurationError { message: String },
}

pub use connection::{DatabaseConnection, PoolSize};
pub use encryption::{EncryptionManager, EncryptedField};
pub use repository::{MessageRepository, MessageQuery, SyncState, SyncStatus};