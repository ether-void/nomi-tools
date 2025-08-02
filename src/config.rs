// ABOUTME: Configuration management for loading settings from environment variables and TOML files
// ABOUTME: Handles validation and environment variable substitution for secure configuration loading

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use crate::logging::LoggingConfig;

/// Configuration error types
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Missing required configuration: {field}")]
    MissingRequired { field: String },
    
    #[error("Invalid configuration value for {field}: {value}")]
    InvalidValue { field: String, value: String },
    
    #[error("Failed to read config file: {path}")]
    FileReadError { path: String },
    
    #[error("Failed to parse TOML: {0}")]
    TomlParseError(#[from] toml::de::Error),
    
    #[error("Environment variable substitution failed: {var}")]
    EnvSubstitutionError { var: String },
}

/// Nomi.ai API configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NomiConfig {
    pub session_token: String,
    pub csrf_token: String,
    pub callback_url: String,
    pub nomi_id: String,
}

/// Database configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub url: String,
    pub encryption_key: String,
    #[serde(default = "default_ssl_mode")]
    pub ssl_mode: String,
}

fn default_ssl_mode() -> String {
    "require".to_string()
}

/// Google Drive configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoogleDriveConfig {
    pub service_account_key: String,
    pub folder_id: String,
    #[serde(default = "default_max_versions")]
    pub max_versions: u32,
}

fn default_max_versions() -> u32 {
    10
}

/// Sync configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default = "default_interval_minutes")]
    pub interval_minutes: u32,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
}

fn default_interval_minutes() -> u32 {
    60
}

fn default_max_retries() -> u32 {
    3
}

/// Main configuration structure
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub nomi: NomiConfig,
    pub database: DatabaseConfig,
    pub google_drive: GoogleDriveConfig,
    pub sync: SyncConfig,
    pub logging: LoggingConfig,
}

impl Config {
    /// Load configuration from environment variables
    pub fn from_env() -> Result<Self, ConfigError> {
        let nomi = NomiConfig {
            session_token: get_required_env("NOMI_SESSION_TOKEN")?,
            csrf_token: get_required_env("NOMI_CSRF_TOKEN")?,
            callback_url: get_required_env("NOMI_CALLBACK_URL")?,
            nomi_id: get_required_env("NOMI_ID")?,
        };

        let database = DatabaseConfig {
            url: get_required_env("DATABASE_URL")?,
            encryption_key: get_required_env("DATABASE_ENCRYPTION_KEY")?,
            ssl_mode: env::var("DATABASE_SSL_MODE").unwrap_or_else(|_| default_ssl_mode()),
        };

        let google_drive = GoogleDriveConfig {
            service_account_key: get_required_env("GOOGLE_SERVICE_ACCOUNT_KEY")?,
            folder_id: get_required_env("GOOGLE_DRIVE_FOLDER_ID")?,
            max_versions: env::var("MAX_BACKUP_VERSIONS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(default_max_versions),
        };

        let sync = SyncConfig {
            interval_minutes: env::var("SYNC_INTERVAL_MINUTES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(default_interval_minutes),
            max_retries: env::var("SYNC_MAX_RETRIES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(default_max_retries),
        };

        let logging = LoggingConfig::default();

        Ok(Config {
            nomi,
            database,
            google_drive,
            sync,
            logging,
        })
    }

    /// Load configuration from TOML file with environment variable substitution
    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self, ConfigError> {
        let path_str = path.as_ref().to_string_lossy().to_string();
        let content = fs::read_to_string(&path).map_err(|_| ConfigError::FileReadError {
            path: path_str.clone(),
        })?;

        let substituted_content = substitute_env_vars(&content)?;
        let config: Config = toml::from_str(&substituted_content)?;
        
        config.validate()?;
        Ok(config)
    }

    /// Load configuration from standard locations, fallback to environment
    pub fn load() -> Result<Self, ConfigError> {
        // Try standard configuration locations in order
        for config_path in Self::get_config_search_paths() {
            if config_path.exists() {
                return Self::from_file(&config_path);
            }
        }
        
        // Fallback to environment variables
        Self::from_env()
    }
    
    /// Get standard configuration file search paths in priority order
    pub fn get_config_search_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        
        // 1. User-specific Nomi config directory: ~/.nomi/config.toml
        if let Some(home_dir) = dirs::home_dir() {
            paths.push(home_dir.join(".nomi").join("config.toml"));
        }
        
        // 2. XDG config directory: ~/.config/nomi/config.toml
        if let Some(config_dir) = dirs::config_dir() {
            paths.push(config_dir.join("nomi").join("config.toml"));
        }
        
        // 3. Current working directory: ./config.toml (backward compatibility)
        paths.push(PathBuf::from("config.toml"));
        
        // 4. System-wide config: /etc/nomi/config.toml (Unix only)
        #[cfg(unix)]
        paths.push(PathBuf::from("/etc/nomi/config.toml"));
        
        paths
    }
    
    /// Create default configuration directories
    #[allow(dead_code)]
    pub fn ensure_config_directories() -> Result<(), ConfigError> {
        // Create ~/.nomi directory if it doesn't exist
        if let Some(home_dir) = dirs::home_dir() {
            let nomi_dir = home_dir.join(".nomi");
            if !nomi_dir.exists() {
                fs::create_dir_all(&nomi_dir).map_err(|e| ConfigError::FileReadError {
                    path: format!("Failed to create {}: {}", nomi_dir.display(), e),
                })?;
            }
        }
        
        // Create ~/.config/nomi directory if it doesn't exist
        if let Some(config_dir) = dirs::config_dir() {
            let nomi_config_dir = config_dir.join("nomi");
            if !nomi_config_dir.exists() {
                fs::create_dir_all(&nomi_config_dir).map_err(|e| ConfigError::FileReadError {
                    path: format!("Failed to create {}: {}", nomi_config_dir.display(), e),
                })?;
            }
        }
        
        Ok(())
    }
    
    /// Get the primary configuration file path for writing
    #[allow(dead_code)]
    pub fn get_primary_config_path() -> Option<PathBuf> {
        if let Some(home_dir) = dirs::home_dir() {
            Some(home_dir.join(".nomi").join("config.toml"))
        } else {
            Some(PathBuf::from("config.toml"))
        }
    }

    /// Validate configuration values
    pub fn validate(&self) -> Result<(), ConfigError> {
        // Validate required fields are not empty
        validate_not_empty("nomi.session_token", &self.nomi.session_token)?;
        validate_not_empty("nomi.csrf_token", &self.nomi.csrf_token)?;
        validate_not_empty("nomi.callback_url", &self.nomi.callback_url)?;
        validate_not_empty("nomi.nomi_id", &self.nomi.nomi_id)?;
        validate_not_empty("database.url", &self.database.url)?;
        validate_not_empty("database.encryption_key", &self.database.encryption_key)?;
        validate_not_empty("google_drive.service_account_key", &self.google_drive.service_account_key)?;
        validate_not_empty("google_drive.folder_id", &self.google_drive.folder_id)?;

        // Validate URL format
        if !self.nomi.callback_url.starts_with("http") {
            return Err(ConfigError::InvalidValue {
                field: "nomi.callback_url".to_string(),
                value: self.nomi.callback_url.clone(),
            });
        }

        if !self.database.url.starts_with("postgres") {
            return Err(ConfigError::InvalidValue {
                field: "database.url".to_string(),
                value: self.database.url.clone(),
            });
        }

        // Validate numeric ranges
        if self.sync.interval_minutes == 0 {
            return Err(ConfigError::InvalidValue {
                field: "sync.interval_minutes".to_string(),
                value: self.sync.interval_minutes.to_string(),
            });
        }

        if self.google_drive.max_versions == 0 {
            return Err(ConfigError::InvalidValue {
                field: "google_drive.max_versions".to_string(),
                value: self.google_drive.max_versions.to_string(),
            });
        }

        Ok(())
    }
}

fn get_required_env(key: &str) -> Result<String, ConfigError> {
    env::var(key).map_err(|_| ConfigError::MissingRequired {
        field: key.to_string(),
    })
}

fn validate_not_empty(field: &str, value: &str) -> Result<(), ConfigError> {
    if value.trim().is_empty() {
        return Err(ConfigError::MissingRequired {
            field: field.to_string(),
        });
    }
    Ok(())
}

/// Substitute environment variables in TOML content
fn substitute_env_vars(content: &str) -> Result<String, ConfigError> {
    let mut result = content.to_string();
    
    // Find all ${VAR_NAME} patterns
    while let Some(start) = result.find("${") {
        if let Some(end) = result[start..].find('}') {
            let end = start + end;
            let var_name = &result[start + 2..end];
            
            let var_value = env::var(var_name).map_err(|_| ConfigError::EnvSubstitutionError {
                var: var_name.to_string(),
            })?;
            
            result.replace_range(start..=end, &var_value);
        } else {
            return Err(ConfigError::EnvSubstitutionError {
                var: "malformed variable reference".to_string(),
            });
        }
    }
    
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;


    #[test]
    #[serial_test::serial]
    fn test_config_from_env_success() {
        // Set up all required environment variables
        env::set_var("NOMI_SESSION_TOKEN", "test_session_token");
        env::set_var("NOMI_CSRF_TOKEN", "test_csrf_token");
        env::set_var("NOMI_CALLBACK_URL", "https://example.com/callback");
        env::set_var("NOMI_ID", "test_nomi_id");
        env::set_var("DATABASE_URL", "postgresql://user:pass@localhost:5432/test");
        env::set_var("DATABASE_ENCRYPTION_KEY", "test_encryption_key_32_bytes_long");
        env::set_var("GOOGLE_SERVICE_ACCOUNT_KEY", "/path/to/service-account.json");
        env::set_var("GOOGLE_DRIVE_FOLDER_ID", "test_folder_id");
        
        let config = Config::from_env().unwrap();
        
        assert_eq!(config.nomi.session_token, "test_session_token");
        assert_eq!(config.nomi.csrf_token, "test_csrf_token");
        assert_eq!(config.nomi.callback_url, "https://example.com/callback");
        assert_eq!(config.nomi.nomi_id, "test_nomi_id");
        assert_eq!(config.database.url, "postgresql://user:pass@localhost:5432/test");
        assert_eq!(config.database.encryption_key, "test_encryption_key_32_bytes_long");
        assert_eq!(config.database.ssl_mode, "require"); // default
        assert_eq!(config.google_drive.service_account_key, "/path/to/service-account.json");
        assert_eq!(config.google_drive.folder_id, "test_folder_id");
        assert_eq!(config.google_drive.max_versions, 10); // default
        assert_eq!(config.sync.interval_minutes, 60); // default
        assert_eq!(config.sync.max_retries, 3); // default
        
        // Clean up
        env::remove_var("NOMI_SESSION_TOKEN");
        env::remove_var("NOMI_CSRF_TOKEN");
        env::remove_var("NOMI_CALLBACK_URL");
        env::remove_var("NOMI_ID");
        env::remove_var("DATABASE_URL");
        env::remove_var("DATABASE_ENCRYPTION_KEY");
        env::remove_var("GOOGLE_SERVICE_ACCOUNT_KEY");
        env::remove_var("GOOGLE_DRIVE_FOLDER_ID");
    }

    #[test]
    #[serial_test::serial]
    fn test_config_from_env_with_optional_values() {
        // Set up all required environment variables first
        env::set_var("NOMI_SESSION_TOKEN", "test_session_token");
        env::set_var("NOMI_CSRF_TOKEN", "test_csrf_token");
        env::set_var("NOMI_CALLBACK_URL", "https://example.com/callback");
        env::set_var("NOMI_ID", "test_nomi_id");
        env::set_var("DATABASE_URL", "postgresql://user:pass@localhost:5432/test");
        env::set_var("DATABASE_ENCRYPTION_KEY", "test_encryption_key_32_bytes_long");
        env::set_var("GOOGLE_SERVICE_ACCOUNT_KEY", "/path/to/service-account.json");
        env::set_var("GOOGLE_DRIVE_FOLDER_ID", "test_folder_id");
        
        // Set optional values
        env::set_var("DATABASE_SSL_MODE", "prefer");
        env::set_var("MAX_BACKUP_VERSIONS", "5");
        env::set_var("SYNC_INTERVAL_MINUTES", "30");
        env::set_var("SYNC_MAX_RETRIES", "5");
        
        let config = Config::from_env().unwrap();
        
        assert_eq!(config.database.ssl_mode, "prefer");
        assert_eq!(config.google_drive.max_versions, 5);
        assert_eq!(config.sync.interval_minutes, 30);
        assert_eq!(config.sync.max_retries, 5);
        
        // Clean up this test's variables
        env::remove_var("NOMI_SESSION_TOKEN");
        env::remove_var("NOMI_CSRF_TOKEN");
        env::remove_var("NOMI_CALLBACK_URL");
        env::remove_var("NOMI_ID");
        env::remove_var("DATABASE_URL");
        env::remove_var("DATABASE_ENCRYPTION_KEY");
        env::remove_var("GOOGLE_SERVICE_ACCOUNT_KEY");
        env::remove_var("GOOGLE_DRIVE_FOLDER_ID");
        env::remove_var("DATABASE_SSL_MODE");
        env::remove_var("MAX_BACKUP_VERSIONS");
        env::remove_var("SYNC_INTERVAL_MINUTES");
        env::remove_var("SYNC_MAX_RETRIES");
    }

    #[test]
    #[serial_test::serial]
    fn test_config_from_env_missing_required() {
        // Ensure all environment variables are cleared
        env::remove_var("NOMI_SESSION_TOKEN");
        env::remove_var("NOMI_CSRF_TOKEN");
        env::remove_var("NOMI_CALLBACK_URL");
        env::remove_var("NOMI_ID");
        env::remove_var("DATABASE_URL");
        env::remove_var("DATABASE_ENCRYPTION_KEY");
        env::remove_var("GOOGLE_SERVICE_ACCOUNT_KEY");
        env::remove_var("GOOGLE_DRIVE_FOLDER_ID");
        
        let result = Config::from_env();
        assert!(result.is_err());
        
        match result.unwrap_err() {
            ConfigError::MissingRequired { field } => {
                assert_eq!(field, "NOMI_SESSION_TOKEN");
            }
            _ => panic!("Expected MissingRequired error"),
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_config_validation_success() {
        // Set up all required environment variables
        env::set_var("NOMI_SESSION_TOKEN", "test_session_token");
        env::set_var("NOMI_CSRF_TOKEN", "test_csrf_token");
        env::set_var("NOMI_CALLBACK_URL", "https://example.com/callback");
        env::set_var("NOMI_ID", "test_nomi_id");
        env::set_var("DATABASE_URL", "postgresql://user:pass@localhost:5432/test");
        env::set_var("DATABASE_ENCRYPTION_KEY", "test_encryption_key_32_bytes_long");
        env::set_var("GOOGLE_SERVICE_ACCOUNT_KEY", "/path/to/service-account.json");
        env::set_var("GOOGLE_DRIVE_FOLDER_ID", "test_folder_id");
        
        let config = Config::from_env().unwrap();
        assert!(config.validate().is_ok());
        
        // Clean up
        env::remove_var("NOMI_SESSION_TOKEN");
        env::remove_var("NOMI_CSRF_TOKEN");
        env::remove_var("NOMI_CALLBACK_URL");
        env::remove_var("NOMI_ID");
        env::remove_var("DATABASE_URL");
        env::remove_var("DATABASE_ENCRYPTION_KEY");
        env::remove_var("GOOGLE_SERVICE_ACCOUNT_KEY");
        env::remove_var("GOOGLE_DRIVE_FOLDER_ID");
    }

    #[test]
    fn test_config_validation_empty_field() {
        let config = Config {
            nomi: NomiConfig {
                session_token: "".to_string(), // Empty
                csrf_token: "test".to_string(),
                callback_url: "https://example.com".to_string(),
                nomi_id: "test".to_string(),
            },
            database: DatabaseConfig {
                url: "postgresql://test".to_string(),
                encryption_key: "test_key".to_string(),
                ssl_mode: "require".to_string(),
            },
            google_drive: GoogleDriveConfig {
                service_account_key: "/path/to/key.json".to_string(),
                folder_id: "folder_id".to_string(),
                max_versions: 10,
            },
            sync: SyncConfig {
                interval_minutes: 60,
                max_retries: 3,
            },
            logging: LoggingConfig::default(),
        };

        let result = config.validate();
        assert!(result.is_err());
        match result.unwrap_err() {
            ConfigError::MissingRequired { field } => {
                assert_eq!(field, "nomi.session_token");
            }
            _ => panic!("Expected MissingRequired error"),
        }
    }

    #[test]
    fn test_config_validation_invalid_url() {
        let config = Config {
            nomi: NomiConfig {
                session_token: "test".to_string(),
                csrf_token: "test".to_string(),
                callback_url: "not-a-url".to_string(), // Invalid URL
                nomi_id: "test".to_string(),
            },
            database: DatabaseConfig {
                url: "postgresql://test".to_string(),
                encryption_key: "test_key".to_string(),
                ssl_mode: "require".to_string(),
            },
            google_drive: GoogleDriveConfig {
                service_account_key: "/path/to/key.json".to_string(),
                folder_id: "folder_id".to_string(),
                max_versions: 10,
            },
            sync: SyncConfig {
                interval_minutes: 60,
                max_retries: 3,
            },
            logging: LoggingConfig::default(),
        };

        let result = config.validate();
        assert!(result.is_err());
        match result.unwrap_err() {
            ConfigError::InvalidValue { field, value } => {
                assert_eq!(field, "nomi.callback_url");
                assert_eq!(value, "not-a-url");
            }
            _ => panic!("Expected InvalidValue error"),
        }
    }

    #[test]
    fn test_config_validation_invalid_database_url() {
        let config = Config {
            nomi: NomiConfig {
                session_token: "test".to_string(),
                csrf_token: "test".to_string(),
                callback_url: "https://example.com".to_string(),
                nomi_id: "test".to_string(),
            },
            database: DatabaseConfig {
                url: "mysql://test".to_string(), // Wrong DB type
                encryption_key: "test_key".to_string(),
                ssl_mode: "require".to_string(),
            },
            google_drive: GoogleDriveConfig {
                service_account_key: "/path/to/key.json".to_string(),
                folder_id: "folder_id".to_string(),
                max_versions: 10,
            },
            sync: SyncConfig {
                interval_minutes: 60,
                max_retries: 3,
            },
            logging: LoggingConfig::default(),
        };

        let result = config.validate();
        assert!(result.is_err());
        match result.unwrap_err() {
            ConfigError::InvalidValue { field, value } => {
                assert_eq!(field, "database.url");
                assert_eq!(value, "mysql://test");
            }
            _ => panic!("Expected InvalidValue error"),
        }
    }

    #[test]
    fn test_config_validation_zero_values() {
        let config = Config {
            nomi: NomiConfig {
                session_token: "test".to_string(),
                csrf_token: "test".to_string(),
                callback_url: "https://example.com".to_string(),
                nomi_id: "test".to_string(),
            },
            database: DatabaseConfig {
                url: "postgresql://test".to_string(),
                encryption_key: "test_key".to_string(),
                ssl_mode: "require".to_string(),
            },
            google_drive: GoogleDriveConfig {
                service_account_key: "/path/to/key.json".to_string(),
                folder_id: "folder_id".to_string(),
                max_versions: 0, // Invalid
            },
            sync: SyncConfig {
                interval_minutes: 0, // Invalid
                max_retries: 3,
            },
            logging: LoggingConfig::default(),
        };

        let result = config.validate();
        assert!(result.is_err());
        // Should catch the first invalid value (sync.interval_minutes)
        match result.unwrap_err() {
            ConfigError::InvalidValue { field, .. } => {
                assert_eq!(field, "sync.interval_minutes");
            }
            _ => panic!("Expected InvalidValue error"),
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_env_var_substitution_success() {
        env::set_var("TEST_VAR", "test_value");
        
        let content = r#"
[nomi]
session_token = "${TEST_VAR}"
"#;
        
        let result = substitute_env_vars(content).unwrap();
        assert!(result.contains("test_value"));
        assert!(!result.contains("${TEST_VAR}"));
        
        env::remove_var("TEST_VAR");
    }

    #[test]
    fn test_env_var_substitution_missing_var() {
        let content = r#"
[nomi]
session_token = "${MISSING_VAR}"
"#;
        
        let result = substitute_env_vars(content);
        assert!(result.is_err());
        match result.unwrap_err() {
            ConfigError::EnvSubstitutionError { var } => {
                assert_eq!(var, "MISSING_VAR");
            }
            _ => panic!("Expected EnvSubstitutionError"),
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_config_from_toml_file() {
        use std::io::Write;
        
        // Set up all required environment variables
        env::set_var("NOMI_SESSION_TOKEN", "test_session_token");
        env::set_var("NOMI_CSRF_TOKEN", "test_csrf_token");
        env::set_var("NOMI_CALLBACK_URL", "https://example.com/callback");
        env::set_var("NOMI_ID", "test_nomi_id");
        env::set_var("DATABASE_URL", "postgresql://user:pass@localhost:5432/test");
        env::set_var("DATABASE_ENCRYPTION_KEY", "test_encryption_key_32_bytes_long");
        env::set_var("GOOGLE_SERVICE_ACCOUNT_KEY", "/path/to/service-account.json");
        env::set_var("GOOGLE_DRIVE_FOLDER_ID", "test_folder_id");
        
        let mut temp_file = std::fs::File::create("test_config.toml").unwrap();
        let toml_content = r#"
[nomi]
session_token = "${NOMI_SESSION_TOKEN}"
csrf_token = "${NOMI_CSRF_TOKEN}"
callback_url = "${NOMI_CALLBACK_URL}"
nomi_id = "${NOMI_ID}"

[database]
url = "${DATABASE_URL}"
encryption_key = "${DATABASE_ENCRYPTION_KEY}"
ssl_mode = "require"

[google_drive]
service_account_key = "${GOOGLE_SERVICE_ACCOUNT_KEY}"
folder_id = "${GOOGLE_DRIVE_FOLDER_ID}"
max_versions = 5

[sync]
interval_minutes = 30
max_retries = 5
"#;
        
        temp_file.write_all(toml_content.as_bytes()).unwrap();
        drop(temp_file);
        
        let config = Config::from_file("test_config.toml").unwrap();
        
        assert_eq!(config.nomi.session_token, "test_session_token");
        assert_eq!(config.database.ssl_mode, "require");
        assert_eq!(config.google_drive.max_versions, 5);
        assert_eq!(config.sync.interval_minutes, 30);
        assert_eq!(config.sync.max_retries, 5);
        
        std::fs::remove_file("test_config.toml").ok();
        
        // Clean up
        env::remove_var("NOMI_SESSION_TOKEN");
        env::remove_var("NOMI_CSRF_TOKEN");
        env::remove_var("NOMI_CALLBACK_URL");
        env::remove_var("NOMI_ID");
        env::remove_var("DATABASE_URL");
        env::remove_var("DATABASE_ENCRYPTION_KEY");
        env::remove_var("GOOGLE_SERVICE_ACCOUNT_KEY");
        env::remove_var("GOOGLE_DRIVE_FOLDER_ID");
    }

    #[test]
    fn test_config_from_nonexistent_file() {
        let result = Config::from_file("nonexistent.toml");
        assert!(result.is_err());
        match result.unwrap_err() {
            ConfigError::FileReadError { path } => {
                assert_eq!(path, "nonexistent.toml");
            }
            _ => panic!("Expected FileReadError"),
        }
    }

    #[test]
    fn test_config_from_invalid_toml() {
        use std::io::Write;
        
        let mut temp_file = std::fs::File::create("invalid.toml").unwrap();
        let invalid_toml = "this is not valid toml [[[";
        temp_file.write_all(invalid_toml.as_bytes()).unwrap();
        drop(temp_file);
        
        let result = Config::from_file("invalid.toml");
        assert!(result.is_err());
        match result.unwrap_err() {
            ConfigError::TomlParseError(_) => (),
            _ => panic!("Expected TomlParseError"),
        }
        
        std::fs::remove_file("invalid.toml").ok();
    }

    #[test]
    fn test_config_search_paths() {
        let paths = Config::get_config_search_paths();
        
        // Should have at least the current directory path
        assert!(!paths.is_empty());
        
        // Should contain current directory config.toml (backward compatibility)
        let has_current_dir = paths.iter().any(|p| p == &PathBuf::from("config.toml"));
        assert!(has_current_dir);
        
        // Should include standard Unix config locations on Unix systems
        #[cfg(unix)]
        {
            let has_etc_path = paths.iter().any(|p| p.starts_with("/etc/nomi"));
            assert!(has_etc_path);
        }
        
        // Should have .nomi directory path if home dir exists
        if dirs::home_dir().is_some() {
            let has_nomi_dir = paths.iter().any(|p| p.to_string_lossy().contains(".nomi"));
            assert!(has_nomi_dir);
        }
    }

    #[test]
    fn test_primary_config_path() {
        let path = Config::get_primary_config_path();
        assert!(path.is_some());
        
        let path = path.unwrap();
        // Should end with config.toml
        assert_eq!(path.file_name().unwrap(), "config.toml");
        
        // Should be in a .nomi directory (if home dir available)
        if dirs::home_dir().is_some() {
            assert!(path.to_string_lossy().contains(".nomi"));
        }
    }

    #[test]
    fn test_ensure_config_directories() {
        // This test just ensures the function doesn't crash
        // Actual directory creation is hard to test reliably across systems
        let result = Config::ensure_config_directories();
        
        // Should not fail in test environment
        // (might fail if no home directory, but that's expected)
        match result {
            Ok(_) => (),
            Err(ConfigError::FileReadError { .. }) => {
                // Acceptable in test environments without proper home directories
            }
            Err(e) => panic!("Unexpected error: {}", e),
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_config_load_priority() {
        // Clean up any existing config files
        let _ = std::fs::remove_file("config.toml");
        
        // Set up environment variables
        env::set_var("NOMI_SESSION_TOKEN", "env_token");
        env::set_var("NOMI_CSRF_TOKEN", "env_csrf");
        env::set_var("NOMI_CALLBACK_URL", "https://example.com/callback");
        env::set_var("NOMI_ID", "env_id");
        env::set_var("DATABASE_URL", "postgresql://env@localhost/test");
        env::set_var("DATABASE_ENCRYPTION_KEY", "env_key_32_characters_long_test");
        env::set_var("GOOGLE_SERVICE_ACCOUNT_KEY", "/env/path/key.json");
        env::set_var("GOOGLE_DRIVE_FOLDER_ID", "env_folder_id");
        
        // Test 1: Test environment fallback when no local config file exists
        // (Note: This test may find user config files, so we test from_env directly)
        let config = Config::from_env().unwrap();
        assert_eq!(config.nomi.session_token, "env_token");
        
        // Test 2: Test file loading directly (isolate from user config files)
        use std::io::Write;
        let mut temp_file = std::fs::File::create("test_config_priority.toml").unwrap();
        let toml_content = r#"
[nomi]
session_token = "${NOMI_SESSION_TOKEN}"
csrf_token = "${NOMI_CSRF_TOKEN}"
callback_url = "${NOMI_CALLBACK_URL}"
nomi_id = "${NOMI_ID}"

[database]
url = "${DATABASE_URL}"
encryption_key = "${DATABASE_ENCRYPTION_KEY}"
ssl_mode = "require"

[google_drive]
service_account_key = "${GOOGLE_SERVICE_ACCOUNT_KEY}"
folder_id = "${GOOGLE_DRIVE_FOLDER_ID}"
max_versions = 5

[sync]
interval_minutes = 30
max_retries = 2
"#;
        temp_file.write_all(toml_content.as_bytes()).unwrap();
        drop(temp_file);
        
        let config = Config::from_file("test_config_priority.toml").unwrap();
        assert_eq!(config.nomi.session_token, "env_token"); // From env var substitution
        assert_eq!(config.google_drive.max_versions, 5); // From TOML file
        assert_eq!(config.sync.interval_minutes, 30); // From TOML file
        
        // Clean up
        std::fs::remove_file("test_config_priority.toml").ok();
        env::remove_var("NOMI_SESSION_TOKEN");
        env::remove_var("NOMI_CSRF_TOKEN");
        env::remove_var("NOMI_CALLBACK_URL");
        env::remove_var("NOMI_ID");
        env::remove_var("DATABASE_URL");
        env::remove_var("DATABASE_ENCRYPTION_KEY");
        env::remove_var("GOOGLE_SERVICE_ACCOUNT_KEY");
        env::remove_var("GOOGLE_DRIVE_FOLDER_ID");
    }
}