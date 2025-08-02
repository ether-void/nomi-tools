// ABOUTME: Comprehensive logging and monitoring system with sensitive data protection
// ABOUTME: Provides structured logging, metrics collection, and health monitoring across all components

pub mod logger;
pub mod metrics;
pub mod health;
pub mod redactor;

pub use metrics::*;

use std::path::PathBuf;
use serde::{Serialize, Deserialize};

/// Logging configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoggingConfig {
    /// Log level (trace, debug, info, warn, error, off)
    #[serde(default = "default_log_level")]
    pub level: String,
    
    /// Log format (json, pretty, compact)
    #[serde(default)]
    pub format: LogFormat,
    
    /// Output destinations
    #[serde(default = "default_outputs")]
    pub outputs: Vec<LogOutput>,
    
    /// Enable metrics collection
    #[serde(default = "default_true")]
    pub enable_metrics: bool,
    
    /// Enable health monitoring
    #[serde(default = "default_true")]
    pub enable_health: bool,
    
    /// Sensitive data redaction patterns
    #[serde(default)]
    pub redaction_patterns: Vec<String>,
}

/// Log output format
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LogFormat {
    Json,      // Structured JSON logging
    Pretty,    // Human-readable format
    Compact,   // Compact single-line format
}

impl Default for LogFormat {
    fn default() -> Self {
        LogFormat::Pretty
    }
}

/// Log output destination
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LogOutput {
    Console,
    File { path: PathBuf, rotate: bool },
    Syslog { facility: String },
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: default_log_level(),
            format: LogFormat::default(),
            outputs: default_outputs(),
            enable_metrics: default_true(),
            enable_health: default_true(),
            redaction_patterns: vec![
                r"session_token".to_string(),
                r"csrf_token".to_string(),
                r"password".to_string(),
                r"encryption_key".to_string(),
                r"content".to_string(),
                r"message".to_string(),
            ],
        }
    }
}

/// Default log level
fn default_log_level() -> String {
    "info".to_string()
}

/// Default outputs
fn default_outputs() -> Vec<LogOutput> {
    vec![LogOutput::Console]
}

/// Default true value
fn default_true() -> bool {
    true
}

/// Initialize logging system
pub fn init_logging(config: &LoggingConfig) -> Result<(), LoggingError> {
    logger::init_logger(config)?;
    
    if config.enable_metrics {
        metrics::init_metrics()?;
    }
    
    if config.enable_health {
        health::init_health_monitoring()?;
    }
    
    Ok(())
}

/// Logging error types
#[derive(Debug, thiserror::Error)]
pub enum LoggingError {
    #[error("Failed to initialize logger: {0}")]
    InitializationError(String),
    
    #[error("Invalid log level: {0}")]
    InvalidLogLevel(String),
    
    #[error("File access error: {0}")]
    FileError(#[from] std::io::Error),
    
    #[error("Configuration error: {0}")]
    ConfigError(String),
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    
    #[test]
    fn test_logging_config_default() {
        let config = LoggingConfig::default();
        
        assert_eq!(config.level, "info");
        assert!(matches!(config.format, LogFormat::Pretty));
        assert_eq!(config.outputs.len(), 1);
        assert!(config.enable_metrics);
        assert!(config.enable_health);
        assert!(!config.redaction_patterns.is_empty());
    }
    
    #[test]
    fn test_logging_config_serialization() {
        let config = LoggingConfig::default();
        
        let json = serde_json::to_string(&config).unwrap();
        let deserialized: LoggingConfig = serde_json::from_str(&json).unwrap();
        
        assert_eq!(config.level, deserialized.level);
        assert_eq!(config.enable_metrics, deserialized.enable_metrics);
    }
    
    #[test]
    fn test_log_output_variants() {
        let console = LogOutput::Console;
        let file = LogOutput::File { 
            path: PathBuf::from("/tmp/test.log"), 
            rotate: true 
        };
        let syslog = LogOutput::Syslog { 
            facility: "local0".to_string() 
        };
        
        // Test serialization
        let _console_json = serde_json::to_string(&console).unwrap();
        let _file_json = serde_json::to_string(&file).unwrap();
        let _syslog_json = serde_json::to_string(&syslog).unwrap();
    }
}