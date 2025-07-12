// ABOUTME: Health monitoring and system status checks for operational visibility
// ABOUTME: Provides health endpoints, dependency checks, and system status reporting

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use serde::{Serialize, Deserialize};
use tokio::sync::RwLock;
use sqlx::PgPool;

use super::{LoggingError, Metrics, metric_names};
use crate::logging::metrics::Timer;

/// Health monitoring system
#[derive(Debug)]
pub struct HealthMonitor {
    start_time: Instant,
    last_check: Arc<RwLock<Instant>>,
    status: Arc<RwLock<SystemHealth>>,
}

/// Overall system health status
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemHealth {
    pub status: HealthStatus,
    pub timestamp: u64,
    pub uptime_seconds: u64,
    pub components: Vec<ComponentHealth>,
    pub checks_performed: u64,
    pub last_error: Option<String>,
}

/// Health status levels
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Unhealthy,
    Unknown,
}

/// Individual component health
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentHealth {
    pub name: String,
    pub status: HealthStatus,
    pub message: String,
    pub last_check: u64,
    pub response_time_ms: Option<f64>,
    pub error_count: u64,
}

/// Health check configuration
#[derive(Debug, Clone)]
pub struct HealthConfig {
    pub check_interval: Duration,
    pub timeout: Duration,
    pub enable_database_check: bool,
    pub enable_api_check: bool,
    pub enable_storage_check: bool,
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self {
            check_interval: Duration::from_secs(30),
            timeout: Duration::from_secs(5),
            enable_database_check: true,
            enable_api_check: false, // Disabled by default to avoid unnecessary API calls
            enable_storage_check: true,
        }
    }
}

impl HealthMonitor {
    /// Create new health monitor
    pub fn new() -> Self {
        let now = Instant::now();
        
        Self {
            start_time: now,
            last_check: Arc::new(RwLock::new(now)),
            status: Arc::new(RwLock::new(SystemHealth {
                status: HealthStatus::Unknown,
                timestamp: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                uptime_seconds: 0,
                components: Vec::new(),
                checks_performed: 0,
                last_error: None,
            })),
        }
    }
    
    /// Get current health status
    pub async fn get_health(&self) -> SystemHealth {
        self.status.read().await.clone()
    }
    
    /// Perform health check for all enabled components
    pub async fn check_health(&self, config: &HealthConfig, db_pool: Option<&PgPool>) -> Result<SystemHealth, LoggingError> {
        let timer = Timer::start(metric_names::HEALTH_CHECK_DURATION);
        let _start_time = Instant::now();
        
        let mut components = Vec::new();
        let mut overall_status = HealthStatus::Healthy;
        let mut error_message = None;
        
        // Database health check
        if config.enable_database_check {
            if let Some(pool) = db_pool {
                match self.check_database_health(pool, config.timeout).await {
                    Ok(component) => {
                        if component.status != HealthStatus::Healthy {
                            overall_status = HealthStatus::Degraded;
                        }
                        components.push(component);
                    }
                    Err(e) => {
                        overall_status = HealthStatus::Unhealthy;
                        error_message = Some(format!("Database check failed: {}", e));
                        components.push(ComponentHealth {
                            name: "database".to_string(),
                            status: HealthStatus::Unhealthy,
                            message: e.to_string(),
                            last_check: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
                            response_time_ms: None,
                            error_count: 1,
                        });
                    }
                }
            }
        }
        
        // Storage health check
        if config.enable_storage_check {
            match self.check_storage_health(config.timeout).await {
                Ok(component) => {
                    if component.status != HealthStatus::Healthy {
                        overall_status = HealthStatus::Degraded;
                    }
                    components.push(component);
                }
                Err(e) => {
                    overall_status = HealthStatus::Unhealthy;
                    error_message = Some(format!("Storage check failed: {}", e));
                    components.push(ComponentHealth {
                        name: "storage".to_string(),
                        status: HealthStatus::Unhealthy,
                        message: e.to_string(),
                        last_check: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
                        response_time_ms: None,
                        error_count: 1,
                    });
                }
            }
        }
        
        // Update health status
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let uptime = self.start_time.elapsed().as_secs();
        
        let health = SystemHealth {
            status: overall_status.clone(),
            timestamp,
            uptime_seconds: uptime,
            components,
            checks_performed: {
                let current = self.status.read().await.checks_performed;
                current + 1
            },
            last_error: error_message,
        };
        
        // Update stored status
        {
            let mut status = self.status.write().await;
            *status = health.clone();
        }
        
        // Update last check time
        {
            let mut last_check = self.last_check.write().await;
            *last_check = Instant::now();
        }
        
        // Record metrics
        timer.stop();
        
        match overall_status {
            HealthStatus::Healthy => Metrics::counter(metric_names::HEALTH_CHECK_SUCCESS, 1),
            _ => Metrics::counter(metric_names::HEALTH_CHECK_ERROR, 1),
        }
        
        Ok(health)
    }
    
    /// Check database connectivity and performance
    async fn check_database_health(&self, pool: &PgPool, timeout: Duration) -> Result<ComponentHealth, LoggingError> {
        let start = Instant::now();
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        
        // Simple connectivity check with timeout
        let result = tokio::time::timeout(timeout, async {
            sqlx::query("SELECT 1").fetch_one(pool).await
        }).await;
        
        let response_time = start.elapsed().as_secs_f64() * 1000.0; // Convert to milliseconds
        
        match result {
            Ok(Ok(_)) => Ok(ComponentHealth {
                name: "database".to_string(),
                status: if response_time < 1000.0 { HealthStatus::Healthy } else { HealthStatus::Degraded },
                message: format!("Database connection healthy ({}ms)", response_time as u64),
                last_check: timestamp,
                response_time_ms: Some(response_time),
                error_count: 0,
            }),
            Ok(Err(e)) => Ok(ComponentHealth {
                name: "database".to_string(),
                status: HealthStatus::Unhealthy,
                message: format!("Database query failed: {}", e),
                last_check: timestamp,
                response_time_ms: Some(response_time),
                error_count: 1,
            }),
            Err(_) => Ok(ComponentHealth {
                name: "database".to_string(),
                status: HealthStatus::Unhealthy,
                message: "Database connection timeout".to_string(),
                last_check: timestamp,
                response_time_ms: None,
                error_count: 1,
            }),
        }
    }
    
    /// Check storage/filesystem health
    async fn check_storage_health(&self, _timeout: Duration) -> Result<ComponentHealth, LoggingError> {
        let start = Instant::now();
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        
        // Check filesystem by writing a temporary file
        let temp_path = std::env::temp_dir().join("nomi_tools_health_check");
        
        let result = tokio::fs::write(&temp_path, b"health check").await
            .and_then(|_| {
                std::fs::remove_file(&temp_path)?;
                Ok(())
            });
        
        let response_time = start.elapsed().as_secs_f64() * 1000.0;
        
        match result {
            Ok(_) => Ok(ComponentHealth {
                name: "storage".to_string(),
                status: HealthStatus::Healthy,
                message: format!("Storage accessible ({}ms)", response_time as u64),
                last_check: timestamp,
                response_time_ms: Some(response_time),
                error_count: 0,
            }),
            Err(e) => Ok(ComponentHealth {
                name: "storage".to_string(),
                status: HealthStatus::Unhealthy,
                message: format!("Storage error: {}", e),
                last_check: timestamp,
                response_time_ms: Some(response_time),
                error_count: 1,
            }),
        }
    }
    
    /// Get health check summary for quick status
    pub async fn get_health_summary(&self) -> HealthSummary {
        let health = self.status.read().await;
        
        HealthSummary {
            status: health.status.clone(),
            uptime_seconds: health.uptime_seconds,
            healthy_components: health.components.iter().filter(|c| c.status == HealthStatus::Healthy).count(),
            total_components: health.components.len(),
            last_check_ago_seconds: {
                let last_check = self.last_check.read().await;
                last_check.elapsed().as_secs()
            },
        }
    }
}

/// Quick health summary
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthSummary {
    pub status: HealthStatus,
    pub uptime_seconds: u64,
    pub healthy_components: usize,
    pub total_components: usize,
    pub last_check_ago_seconds: u64,
}

/// Global health monitor instance
static HEALTH_MONITOR: once_cell::sync::Lazy<HealthMonitor> = 
    once_cell::sync::Lazy::new(|| HealthMonitor::new());

/// Initialize health monitoring system
pub fn init_health_monitoring() -> Result<(), LoggingError> {
    // Initialize global health monitor
    let _monitor = &*HEALTH_MONITOR;
    
    tracing::info!("Health monitoring system initialized");
    Ok(())
}

/// Get global health monitor
pub fn get_health_monitor() -> &'static HealthMonitor {
    &*HEALTH_MONITOR
}

/// Convenience function to check system health
pub async fn check_system_health(config: &HealthConfig, db_pool: Option<&PgPool>) -> Result<SystemHealth, LoggingError> {
    HEALTH_MONITOR.check_health(config, db_pool).await
}

/// Convenience function to get health summary
pub async fn get_system_health_summary() -> HealthSummary {
    HEALTH_MONITOR.get_health_summary().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    
    #[tokio::test]
    async fn test_health_monitor_creation() {
        let monitor = HealthMonitor::new();
        let health = monitor.get_health().await;
        
        assert_eq!(health.status, HealthStatus::Unknown);
        assert_eq!(health.components.len(), 0);
        assert_eq!(health.checks_performed, 0);
    }
    
    #[tokio::test]
    async fn test_health_config_default() {
        let config = HealthConfig::default();
        
        assert_eq!(config.check_interval, Duration::from_secs(30));
        assert_eq!(config.timeout, Duration::from_secs(5));
        assert!(config.enable_database_check);
        assert!(!config.enable_api_check);
        assert!(config.enable_storage_check);
    }
    
    #[tokio::test]
    async fn test_storage_health_check() {
        let monitor = HealthMonitor::new();
        let config = HealthConfig::default();
        
        let result = monitor.check_storage_health(config.timeout).await;
        assert!(result.is_ok());
        
        let component = result.unwrap();
        assert_eq!(component.name, "storage");
        assert!(component.response_time_ms.is_some());
    }
    
    #[tokio::test]
    async fn test_health_check_without_database() {
        let monitor = HealthMonitor::new();
        let mut config = HealthConfig::default();
        config.enable_database_check = false;
        config.enable_api_check = false;
        
        let result = monitor.check_health(&config, None).await;
        assert!(result.is_ok());
        
        let health = result.unwrap();
        assert_eq!(health.components.len(), 1); // Only storage check
        assert!(health.components.iter().any(|c| c.name == "storage"));
    }
    
    #[tokio::test]
    async fn test_health_summary() {
        let monitor = HealthMonitor::new();
        let config = HealthConfig {
            enable_database_check: false,
            enable_api_check: false,
            ..HealthConfig::default()
        };
        
        // Perform a health check first
        let _ = monitor.check_health(&config, None).await;
        
        let summary = monitor.get_health_summary().await;
        assert!(summary.total_components > 0);
        assert!(summary.uptime_seconds >= 0);
    }
    
    #[tokio::test]
    async fn test_global_health_monitor() {
        let _monitor = get_health_monitor();
        
        let config = HealthConfig {
            enable_database_check: false,
            enable_api_check: false,
            ..HealthConfig::default()
        };
        
        let result = check_system_health(&config, None).await;
        assert!(result.is_ok());
        
        let summary = get_system_health_summary().await;
        assert!(summary.total_components >= 0);
    }
    
    #[tokio::test]
    async fn test_health_status_levels() {
        // Test health status serialization
        let status = HealthStatus::Healthy;
        let json = serde_json::to_string(&status).unwrap();
        let deserialized: HealthStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(status, deserialized);
    }
    
    #[tokio::test]
    async fn test_component_health_serialization() {
        let component = ComponentHealth {
            name: "test".to_string(),
            status: HealthStatus::Healthy,
            message: "Test component".to_string(),
            last_check: 1234567890,
            response_time_ms: Some(42.5),
            error_count: 0,
        };
        
        let json = serde_json::to_string(&component).unwrap();
        let deserialized: ComponentHealth = serde_json::from_str(&json).unwrap();
        
        assert_eq!(component.name, deserialized.name);
        assert_eq!(component.status, deserialized.status);
        assert_eq!(component.response_time_ms, deserialized.response_time_ms);
    }
    
    #[tokio::test]
    async fn test_system_health_serialization() {
        let health = SystemHealth {
            status: HealthStatus::Healthy,
            timestamp: 1234567890,
            uptime_seconds: 3600,
            components: vec![
                ComponentHealth {
                    name: "test".to_string(),
                    status: HealthStatus::Healthy,
                    message: "OK".to_string(),
                    last_check: 1234567890,
                    response_time_ms: Some(10.0),
                    error_count: 0,
                }
            ],
            checks_performed: 5,
            last_error: None,
        };
        
        let json = serde_json::to_string(&health).unwrap();
        let deserialized: SystemHealth = serde_json::from_str(&json).unwrap();
        
        assert_eq!(health.status, deserialized.status);
        assert_eq!(health.uptime_seconds, deserialized.uptime_seconds);
        assert_eq!(health.components.len(), deserialized.components.len());
    }
}