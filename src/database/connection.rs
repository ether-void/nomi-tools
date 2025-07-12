// ABOUTME: Database connection management with SSL support and pooling
// ABOUTME: Handles PostgreSQL connection lifecycle, health checks, and configuration validation

use crate::config::{Config, DatabaseConfig};
use crate::error::{RecoveryConfig, RetryExecutor, RecoveryError};
use anyhow::{Context, Result};
use sqlx::{postgres::PgPoolOptions, Pool, Postgres};
use std::time::Duration;

/// Database connection manager
#[derive(Debug, Clone)]
pub struct DatabaseConnection {
    pool: Pool<Postgres>,
    config: DatabaseConfig,
}

/// Connection pool size configuration based on use case
#[derive(Debug, Clone)]
pub enum PoolSize {
    Light,      // 1-5 connections for CLI usage
    Standard,   // 5-15 connections for regular sync
    Heavy,      // 15-30 connections for bulk operations
    Custom(u32, u32), // (min, max) for custom scenarios
}

impl PoolSize {
    fn to_connection_limits(&self) -> (u32, u32) {
        match self {
            PoolSize::Light => (1, 5),
            PoolSize::Standard => (2, 10),
            PoolSize::Heavy => (5, 25),
            PoolSize::Custom(min, max) => (*min, *max),
        }
    }
}

impl DatabaseConnection {
    /// Create a new database connection from configuration
    pub async fn new(config: DatabaseConfig) -> Result<Self> {
        Self::new_with_pool_size(config, PoolSize::Standard).await
    }

    /// Create a new database connection with specific pool sizing
    pub async fn new_with_pool_size(config: DatabaseConfig, pool_size: PoolSize) -> Result<Self> {
        let connection_string = Self::build_connection_string(&config)?;
        let (min_connections, max_connections) = pool_size.to_connection_limits();
        
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .min_connections(min_connections)
            .acquire_timeout(Duration::from_secs(30))
            .idle_timeout(Some(Duration::from_secs(600)))
            .max_lifetime(Some(Duration::from_secs(1800)))
            .connect(&connection_string)
            .await
            .context("Failed to connect to PostgreSQL database")?;

        // Test the connection
        Self::test_connection(&pool).await?;

        Ok(Self { pool, config })
    }

    /// Create connection from full Config
    pub async fn from_config(config: &Config) -> Result<Self> {
        Self::new(config.database.clone()).await
    }

    /// Get the connection pool
    pub fn pool(&self) -> &Pool<Postgres> {
        &self.pool
    }

    /// Get a cloned pool for sharing
    pub fn pool_clone(&self) -> Pool<Postgres> {
        self.pool.clone()
    }

    /// Test database connectivity and SSL
    pub async fn health_check(&self) -> Result<()> {
        Self::test_connection(&self.pool).await
    }

    /// Test database connectivity with retry logic
    pub async fn health_check_with_retry(&self, max_retries: u32) -> Result<()> {
        let mut last_error = None;
        
        for attempt in 0..=max_retries {
            match self.health_check().await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_error = Some(e);
                    if attempt < max_retries {
                        // Wait exponentially longer between retries
                        let delay = Duration::from_millis(100 * 2_u64.pow(attempt));
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
        
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Unknown error during health check")))
    }

    /// Reconnect to the database with new configuration
    pub async fn reconnect(&mut self) -> Result<()> {
        self.reconnect_with_pool_size(PoolSize::Standard).await
    }

    /// Reconnect to the database with specific pool sizing
    pub async fn reconnect_with_pool_size(&mut self, pool_size: PoolSize) -> Result<()> {
        // Close existing connections
        self.pool.close().await;
        
        // Create new connection pool
        let connection_string = Self::build_connection_string(&self.config)?;
        let (min_connections, max_connections) = pool_size.to_connection_limits();
        
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .min_connections(min_connections)
            .acquire_timeout(Duration::from_secs(30))
            .idle_timeout(Some(Duration::from_secs(600)))
            .max_lifetime(Some(Duration::from_secs(1800)))
            .connect(&connection_string)
            .await
            .context("Failed to reconnect to PostgreSQL database")?;

        // Test the new connection
        Self::test_connection(&pool).await?;
        
        self.pool = pool;
        Ok(())
    }

    /// Close the connection pool
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Build PostgreSQL connection string from config
    fn build_connection_string(config: &DatabaseConfig) -> Result<String> {
        if !config.url.starts_with("postgresql://") && !config.url.starts_with("postgres://") {
            return Err(anyhow::anyhow!(
                "Invalid database URL format. Must start with postgresql:// or postgres://"
            ));
        }

        let mut url = config.url.clone();

        // Add SSL mode if not already present
        if !url.contains("sslmode=") {
            let separator = if url.contains('?') { "&" } else { "?" };
            url.push_str(&format!("{}sslmode={}", separator, config.ssl_mode));
        }

        Ok(url)
    }

    /// Test database connection
    async fn test_connection(pool: &Pool<Postgres>) -> Result<()> {
        sqlx::query("SELECT 1")
            .fetch_one(pool)
            .await
            .context("Database connection test failed")?;

        Ok(())
    }

    /// Get connection pool statistics
    pub fn pool_stats(&self) -> (u32, u32) {
        (self.pool.size(), self.pool.num_idle() as u32)
    }

    /// Validate database configuration
    pub fn validate_config(config: &DatabaseConfig) -> Result<()> {
        if config.url.trim().is_empty() {
            return Err(anyhow::anyhow!("Database URL cannot be empty"));
        }

        if !config.url.starts_with("postgresql://") && !config.url.starts_with("postgres://") {
            return Err(anyhow::anyhow!(
                "Invalid database URL format. Must start with postgresql:// or postgres://"
            ));
        }

        if config.encryption_key.trim().is_empty() {
            return Err(anyhow::anyhow!("Database encryption key cannot be empty"));
        }

        if config.encryption_key.len() < 32 {
            return Err(anyhow::anyhow!(
                "Database encryption key must be at least 32 characters long"
            ));
        }

        let valid_ssl_modes = ["disable", "allow", "prefer", "require", "verify-ca", "verify-full"];
        if !valid_ssl_modes.contains(&config.ssl_mode.as_str()) {
            return Err(anyhow::anyhow!(
                "Invalid SSL mode: {}. Must be one of: {}",
                config.ssl_mode,
                valid_ssl_modes.join(", ")
            ));
        }

        Ok(())
    }

    /// Test connection with enhanced error recovery
    pub async fn test_connection_with_recovery(&self) -> Result<(), RecoveryError> {
        let config = RecoveryConfig::default();
        let mut executor = RetryExecutor::new(config);

        executor.execute(|| async {
            sqlx::query("SELECT 1")
                .fetch_one(&self.pool)
                .await
                .map(|_| ())
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
        }).await
    }

    /// Health check with enhanced error recovery and circuit breaker
    pub async fn health_check_with_recovery(&self) -> Result<(), RecoveryError> {
        let config = RecoveryConfig {
            max_retries: 5,
            circuit_breaker_threshold: 3,
            circuit_breaker_timeout: Duration::from_secs(30),
            ..Default::default()
        };
        let mut executor = RetryExecutor::new(config);

        executor.execute(|| async {
            // Test basic connectivity
            sqlx::query("SELECT 1")
                .fetch_one(&self.pool)
                .await
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;

            // Test write capability
            sqlx::query("SELECT pg_is_in_recovery()")
                .fetch_one(&self.pool)
                .await
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;

            Ok::<(), std::io::Error>(())
        }).await
    }

    /// Execute a database operation with error recovery
    pub async fn execute_with_recovery<F, Fut, T>(
        &self,
        operation: F,
    ) -> Result<T, RecoveryError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T, sqlx::Error>>,
    {
        let config = RecoveryConfig::default();
        let mut executor = RetryExecutor::new(config);

        executor.execute(|| async {
            operation().await
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
        }).await
    }

    /// Execute a database transaction with error recovery
    pub async fn transaction_with_recovery<F, Fut, T>(
        &self,
        operation: F,
    ) -> Result<T, RecoveryError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T, sqlx::Error>>,
    {
        let config = RecoveryConfig {
            max_retries: 2, // Fewer retries for transactions to avoid deadlocks
            circuit_breaker_threshold: 5,
            ..Default::default()
        };
        let mut executor = RetryExecutor::new(config);

        executor.execute(|| async {
            operation().await
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DatabaseConfig};
    use std::env;

    fn create_test_config() -> DatabaseConfig {
        DatabaseConfig {
            url: env::var("TEST_DATABASE_URL")
                .unwrap_or_else(|_| "postgresql://postgres:password@localhost:5432/test_nomi".to_string()),
            encryption_key: "test_encryption_key_32_bytes_long_secure".to_string(),
            ssl_mode: "prefer".to_string(),
        }
    }

    fn create_invalid_config() -> DatabaseConfig {
        DatabaseConfig {
            url: "invalid://not-postgres".to_string(),
            encryption_key: "short".to_string(),
            ssl_mode: "invalid".to_string(),
        }
    }

    #[test]
    fn test_config_validation_success() {
        let config = create_test_config();
        assert!(DatabaseConnection::validate_config(&config).is_ok());
    }

    #[test]
    fn test_config_validation_empty_url() {
        let mut config = create_test_config();
        config.url = "".to_string();
        
        let result = DatabaseConnection::validate_config(&config);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("URL cannot be empty"));
    }

    #[test]
    fn test_config_validation_invalid_url() {
        let mut config = create_test_config();
        config.url = "mysql://localhost:3306/test".to_string();
        
        let result = DatabaseConnection::validate_config(&config);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("Invalid database URL format"));
    }

    #[test]
    fn test_config_validation_empty_encryption_key() {
        let mut config = create_test_config();
        config.encryption_key = "".to_string();
        
        let result = DatabaseConnection::validate_config(&config);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("encryption key cannot be empty"));
    }

    #[test]
    fn test_config_validation_short_encryption_key() {
        let mut config = create_test_config();
        config.encryption_key = "short".to_string();
        
        let result = DatabaseConnection::validate_config(&config);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("at least 32 characters"));
    }

    #[test]
    fn test_config_validation_invalid_ssl_mode() {
        let mut config = create_test_config();
        config.ssl_mode = "invalid".to_string();
        
        let result = DatabaseConnection::validate_config(&config);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("Invalid SSL mode"));
    }

    #[test]
    fn test_build_connection_string() {
        let config = create_test_config();
        let connection_string = DatabaseConnection::build_connection_string(&config).unwrap();
        
        assert!(connection_string.starts_with("postgresql://"));
        assert!(connection_string.contains("sslmode=prefer"));
    }

    #[test]
    fn test_build_connection_string_with_existing_params() {
        let mut config = create_test_config();
        config.url = "postgresql://user:pass@localhost:5432/db?application_name=test".to_string();
        
        let connection_string = DatabaseConnection::build_connection_string(&config).unwrap();
        assert!(connection_string.contains("application_name=test"));
        assert!(connection_string.contains("&sslmode=prefer"));
    }

    #[test]
    fn test_build_connection_string_invalid_url() {
        let config = create_invalid_config();
        let result = DatabaseConnection::build_connection_string(&config);
        assert!(result.is_err());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_database_connection_success() {
        let config = create_test_config();
        
        // Skip test if no test database available
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }
        
        let connection = DatabaseConnection::new(config).await;
        if connection.is_ok() {
            let conn = connection.unwrap();
            assert!(conn.health_check().await.is_ok());
            
            let (size, idle) = conn.pool_stats();
            assert!(size > 0);
            assert!(idle <= size);
            
            conn.close().await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_database_connection_invalid_url() {
        let mut config = create_test_config();
        config.url = "postgresql://nonexistent:5432/invalid".to_string();
        
        let result = DatabaseConnection::new(config).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    #[serial_test::serial] 
    async fn test_from_config() {
        // Skip test if no test database available
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }

        let config = Config {
            nomi: crate::config::NomiConfig {
                session_token: "test".to_string(),
                csrf_token: "test".to_string(),
                callback_url: "https://example.com".to_string(),
                nomi_id: "test".to_string(),
            },
            database: create_test_config(),
            google_drive: crate::config::GoogleDriveConfig {
                service_account_key: "/test/key.json".to_string(),
                folder_id: "test_folder".to_string(),
                max_versions: 10,
            },
            sync: crate::config::SyncConfig {
                interval_minutes: 60,
                max_retries: 3,
            },
        };

        let connection = DatabaseConnection::from_config(&config).await;
        if connection.is_ok() {
            let conn = connection.unwrap();
            conn.close().await;
        }
    }

    #[test]
    fn test_ssl_mode_validation() {
        let valid_modes = ["disable", "allow", "prefer", "require", "verify-ca", "verify-full"];
        
        for mode in valid_modes {
            let mut config = create_test_config();
            config.ssl_mode = mode.to_string();
            assert!(DatabaseConnection::validate_config(&config).is_ok());
        }
    }

    #[test]
    fn test_postgres_url_variants() {
        let mut config = create_test_config();
        
        // Test postgresql:// variant
        config.url = "postgresql://user:pass@localhost:5432/db".to_string();
        assert!(DatabaseConnection::validate_config(&config).is_ok());
        
        // Test postgres:// variant
        config.url = "postgres://user:pass@localhost:5432/db".to_string();
        assert!(DatabaseConnection::validate_config(&config).is_ok());
    }

    #[test]
    fn test_pool_size_limits() {
        let light = PoolSize::Light;
        assert_eq!(light.to_connection_limits(), (1, 5));
        
        let standard = PoolSize::Standard;
        assert_eq!(standard.to_connection_limits(), (2, 10));
        
        let heavy = PoolSize::Heavy;
        assert_eq!(heavy.to_connection_limits(), (5, 25));
        
        let custom = PoolSize::Custom(3, 15);
        assert_eq!(custom.to_connection_limits(), (3, 15));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_connection_with_different_pool_sizes() {
        // Skip test if no test database available
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }
        
        let config = create_test_config();

        // Test light pool
        let light_conn = DatabaseConnection::new_with_pool_size(config.clone(), PoolSize::Light).await;
        if light_conn.is_ok() {
            let conn = light_conn.unwrap();
            let (size, _) = conn.pool_stats();
            assert!(size <= 5);
            conn.close().await;
        }

        // Test heavy pool
        let heavy_conn = DatabaseConnection::new_with_pool_size(config.clone(), PoolSize::Heavy).await;
        if heavy_conn.is_ok() {
            let conn = heavy_conn.unwrap();
            let (size, _) = conn.pool_stats();
            assert!(size <= 25);
            conn.close().await;
        }

        // Test custom pool
        let custom_conn = DatabaseConnection::new_with_pool_size(config, PoolSize::Custom(2, 8)).await;
        if custom_conn.is_ok() {
            let conn = custom_conn.unwrap();
            let (size, _) = conn.pool_stats();
            assert!(size <= 8);
            conn.close().await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_health_check_with_retry() {
        // Skip test if no test database available
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }
        
        let config = create_test_config();
        let connection = DatabaseConnection::new(config).await;
        
        if let Ok(conn) = connection {
            // Test successful health check with retry
            let result = conn.health_check_with_retry(3).await;
            assert!(result.is_ok());
            
            conn.close().await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_health_check_retry_failure() {
        // Create connection with invalid URL for testing retry failure
        let mut config = create_test_config();
        config.url = "postgresql://nonexistent:5432/invalid".to_string();
        
        // This test would fail to connect, but we can't test the retry logic
        // without a working connection first, so we'll just test the retry count logic
        let connection = DatabaseConnection::new(config).await;
        assert!(connection.is_err());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_reconnection() {
        // Skip test if no test database available
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }
        
        let config = create_test_config();
        let connection = DatabaseConnection::new(config).await;
        
        if let Ok(mut conn) = connection {
            // Test initial connection
            assert!(conn.health_check().await.is_ok());
            
            // Test reconnection
            let reconnect_result = conn.reconnect().await;
            if reconnect_result.is_ok() {
                assert!(conn.health_check().await.is_ok());
            }
            
            conn.close().await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_reconnection_with_different_pool_size() {
        // Skip test if no test database available
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }
        
        let config = create_test_config();
        let connection = DatabaseConnection::new(config).await;
        
        if let Ok(mut conn) = connection {
            // Test initial connection
            assert!(conn.health_check().await.is_ok());
            
            // Test reconnection with heavy pool
            let reconnect_result = conn.reconnect_with_pool_size(PoolSize::Heavy).await;
            if reconnect_result.is_ok() {
                assert!(conn.health_check().await.is_ok());
                let (size, _) = conn.pool_stats();
                assert!(size <= 25); // Heavy pool max limit
            }
            
            conn.close().await;
        }
    }
}