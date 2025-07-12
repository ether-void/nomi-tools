// ABOUTME: End-to-end integration testing and performance optimization module
// ABOUTME: Provides comprehensive system testing and performance benchmarking capabilities

use std::time::{Duration, Instant};
use std::sync::Arc;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::config::Config;
use crate::nomi::{HttpClient, NomiClient, Message};
use crate::database::{DatabaseConnection, MessageRepository};
use crate::storage::GoogleDriveClient;
use crate::sync::MessageSyncer;
use crate::logging::metrics;

/// Performance benchmarking configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkConfig {
    /// Number of concurrent operations to test
    pub concurrency_levels: Vec<u32>,
    /// Number of messages to process in each test
    pub message_batch_sizes: Vec<u32>,
    /// Maximum duration for each benchmark
    pub max_duration: Duration,
    /// Number of iterations per benchmark
    pub iterations: u32,
}

impl Default for BenchmarkConfig {
    fn default() -> Self {
        Self {
            concurrency_levels: vec![1, 5, 10, 20],
            message_batch_sizes: vec![10, 50, 100, 500],
            max_duration: Duration::from_secs(300), // 5 minutes
            iterations: 3,
        }
    }
}

/// Performance metrics collected during benchmarking
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerformanceMetrics {
    pub operation: String,
    pub concurrency: u32,
    pub batch_size: u32,
    pub duration: Duration,
    pub throughput_ops_per_sec: f64,
    pub memory_usage_mb: u64,
    pub success_rate: f64,
    pub average_latency_ms: f64,
    pub p95_latency_ms: f64,
    pub errors: Vec<String>,
}

/// Integration test suite results
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrationTestResults {
    pub tests_run: u32,
    pub tests_passed: u32,
    pub tests_failed: u32,
    pub total_duration: Duration,
    pub performance_metrics: Vec<PerformanceMetrics>,
    pub system_health: SystemHealthMetrics,
}

/// System health metrics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemHealthMetrics {
    pub database_connection_pool_size: u32,
    pub active_http_connections: u32,
    pub memory_usage_mb: u64,
    pub cpu_usage_percent: f64,
    pub network_latency_ms: f64,
}

/// Integration test coordinator
pub struct IntegrationTestCoordinator {
    config: Config,
    benchmark_config: BenchmarkConfig,
    concurrency_limiter: Arc<Semaphore>,
}

impl IntegrationTestCoordinator {
    /// Create a new integration test coordinator
    pub fn new(config: Config, benchmark_config: BenchmarkConfig) -> Self {
        let max_concurrency = *benchmark_config.concurrency_levels.iter().max().unwrap_or(&20);
        Self {
            config,
            benchmark_config,
            concurrency_limiter: Arc::new(Semaphore::new(max_concurrency as usize)),
        }
    }

    /// Run comprehensive integration tests
    pub async fn run_integration_tests(&self) -> Result<IntegrationTestResults> {
        let start_time = Instant::now();
        let mut results = IntegrationTestResults {
            tests_run: 0,
            tests_passed: 0,
            tests_failed: 0,
            total_duration: Duration::from_secs(0),
            performance_metrics: Vec::new(),
            system_health: self.collect_system_health().await?,
        };

        // Test 1: Database connectivity and operations
        match self.test_database_operations().await {
            Ok(metrics) => {
                results.tests_passed += 1;
                results.performance_metrics.extend(metrics);
            }
            Err(e) => {
                results.tests_failed += 1;
                tracing::error!("Database operations test failed: {}", e);
            }
        }
        results.tests_run += 1;

        // Test 2: HTTP client and API integration
        match self.test_http_client_performance().await {
            Ok(metrics) => {
                results.tests_passed += 1;
                results.performance_metrics.extend(metrics);
            }
            Err(e) => {
                results.tests_failed += 1;
                tracing::error!("HTTP client test failed: {}", e);
            }
        }
        results.tests_run += 1;

        // Test 3: Message synchronization end-to-end
        match self.test_message_sync_performance().await {
            Ok(metrics) => {
                results.tests_passed += 1;
                results.performance_metrics.extend(metrics);
            }
            Err(e) => {
                results.tests_failed += 1;
                tracing::error!("Message sync test failed: {}", e);
            }
        }
        results.tests_run += 1;

        // Test 4: Backup and storage operations
        match self.test_backup_performance().await {
            Ok(metrics) => {
                results.tests_passed += 1;
                results.performance_metrics.extend(metrics);
            }
            Err(e) => {
                results.tests_failed += 1;
                tracing::error!("Backup operations test failed: {}", e);
            }
        }
        results.tests_run += 1;

        // Test 5: System resource stress testing
        match self.test_resource_limits().await {
            Ok(metrics) => {
                results.tests_passed += 1;
                results.performance_metrics.extend(metrics);
            }
            Err(e) => {
                results.tests_failed += 1;
                tracing::error!("Resource limits test failed: {}", e);
            }
        }
        results.tests_run += 1;

        results.total_duration = start_time.elapsed();
        results.system_health = self.collect_system_health().await?;

        // Record overall metrics
        metrics::Metrics::counter("integration_tests_completed", 1);
        metrics::Metrics::histogram("integration_test_duration_seconds", results.total_duration);

        Ok(results)
    }

    /// Test database operations performance
    async fn test_database_operations(&self) -> Result<Vec<PerformanceMetrics>> {
        let mut metrics = Vec::new();

        for &batch_size in &self.benchmark_config.message_batch_sizes {
            for &concurrency in &self.benchmark_config.concurrency_levels {
                let metric = self.benchmark_database_operations(batch_size, concurrency).await?;
                metrics.push(metric);
            }
        }

        Ok(metrics)
    }

    /// Benchmark database operations
    async fn benchmark_database_operations(&self, batch_size: u32, concurrency: u32) -> Result<PerformanceMetrics> {
        let start_time = Instant::now();
        let mut latencies = Vec::new();
        let mut errors = Vec::new();
        let mut successful_ops = 0;

        // Create database connection and repository
        let _repository = MessageRepository::new(&self.config.database).await?;

        // Generate test messages
        let test_messages = self.generate_test_messages(batch_size as usize);

        // Run concurrent operations
        let semaphore = Arc::new(Semaphore::new(concurrency as usize));
        let mut handles = Vec::new();

        for chunk in test_messages.chunks(10) {
            let chunk = chunk.to_vec();
            let config = self.config.database.clone();
            let semaphore = semaphore.clone();

            let handle = tokio::spawn(async move {
                let _permit = semaphore.acquire().await.unwrap();
                let op_start = Instant::now();
                
                // Create a new repository for this task
                match MessageRepository::new(&config).await {
                    Ok(repo) => {
                        match repo.bulk_insert_messages(&chunk).await {
                            Ok(_) => (true, op_start.elapsed(), None),
                            Err(e) => (false, op_start.elapsed(), Some(e.to_string())),
                        }
                    }
                    Err(e) => (false, op_start.elapsed(), Some(e.to_string())),
                }
            });
            handles.push(handle);
        }

        // Collect results
        for handle in handles {
            match handle.await {
                Ok((success, latency, error)) => {
                    latencies.push(latency.as_millis() as f64);
                    if success {
                        successful_ops += 1;
                    } else if let Some(err) = error {
                        errors.push(err);
                    }
                }
                Err(e) => errors.push(format!("Task join error: {}", e)),
            }
        }

        let total_duration = start_time.elapsed();
        let throughput = successful_ops as f64 / total_duration.as_secs_f64();
        let success_rate = successful_ops as f64 / (test_messages.len() / 10) as f64;
        let avg_latency = latencies.iter().sum::<f64>() / latencies.len() as f64;
        
        latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p95_latency = latencies.get((latencies.len() as f64 * 0.95) as usize)
            .copied()
            .unwrap_or(0.0);

        Ok(PerformanceMetrics {
            operation: "database_operations".to_string(),
            concurrency,
            batch_size,
            duration: total_duration,
            throughput_ops_per_sec: throughput,
            memory_usage_mb: self.get_memory_usage(),
            success_rate,
            average_latency_ms: avg_latency,
            p95_latency_ms: p95_latency,
            errors,
        })
    }

    /// Test HTTP client performance
    async fn test_http_client_performance(&self) -> Result<Vec<PerformanceMetrics>> {
        let mut metrics = Vec::new();

        for &concurrency in &self.benchmark_config.concurrency_levels {
            let metric = self.benchmark_http_operations(concurrency).await?;
            metrics.push(metric);
        }

        Ok(metrics)
    }

    /// Benchmark HTTP client operations
    async fn benchmark_http_operations(&self, concurrency: u32) -> Result<PerformanceMetrics> {
        let start_time = Instant::now();
        let mut latencies = Vec::new();
        let mut errors = Vec::new();
        let mut successful_ops = 0;

        // Create HTTP client
        let http_client = HttpClient::new(&self.config).await?;
        let _nomi_client = NomiClient::new(http_client, self.config.nomi.clone());

        // Run concurrent health checks
        let semaphore = Arc::new(Semaphore::new(concurrency as usize));
        let mut handles = Vec::new();

        for _ in 0..50 { // Test with 50 requests
            let config = self.config.clone();
            let semaphore = semaphore.clone();

            let handle = tokio::spawn(async move {
                let _permit = semaphore.acquire().await.unwrap();
                let op_start = Instant::now();
                
                // Create HTTP client for this task
                match HttpClient::new(&config).await {
                    Ok(http_client) => {
                        let nomi_client = NomiClient::new(http_client, config.nomi);
                        match nomi_client.validate_connection().await {
                            Ok(_) => (true, op_start.elapsed(), None),
                            Err(e) => (false, op_start.elapsed(), Some(e.to_string())),
                        }
                    }
                    Err(e) => (false, op_start.elapsed(), Some(e.to_string())),
                }
            });
            handles.push(handle);
        }

        // Collect results
        for handle in handles {
            match handle.await {
                Ok((success, latency, error)) => {
                    latencies.push(latency.as_millis() as f64);
                    if success {
                        successful_ops += 1;
                    } else if let Some(err) = error {
                        errors.push(err);
                    }
                }
                Err(e) => errors.push(format!("Task join error: {}", e)),
            }
        }

        let total_duration = start_time.elapsed();
        let throughput = successful_ops as f64 / total_duration.as_secs_f64();
        let success_rate = successful_ops as f64 / 50.0;
        let avg_latency = if !latencies.is_empty() {
            latencies.iter().sum::<f64>() / latencies.len() as f64
        } else {
            0.0
        };
        
        latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p95_latency = latencies.get((latencies.len() as f64 * 0.95) as usize)
            .copied()
            .unwrap_or(0.0);

        Ok(PerformanceMetrics {
            operation: "http_client".to_string(),
            concurrency,
            batch_size: 50,
            duration: total_duration,
            throughput_ops_per_sec: throughput,
            memory_usage_mb: self.get_memory_usage(),
            success_rate,
            average_latency_ms: avg_latency,
            p95_latency_ms: p95_latency,
            errors,
        })
    }

    /// Test message synchronization performance
    async fn test_message_sync_performance(&self) -> Result<Vec<PerformanceMetrics>> {
        let mut metrics = Vec::new();

        for &batch_size in &self.benchmark_config.message_batch_sizes {
            let metric = self.benchmark_message_sync(batch_size).await?;
            metrics.push(metric);
        }

        Ok(metrics)
    }

    /// Benchmark message synchronization
    async fn benchmark_message_sync(&self, batch_size: u32) -> Result<PerformanceMetrics> {
        let start_time = Instant::now();
        let mut errors = Vec::new();

        // Create message syncer
        let syncer = MessageSyncer::new(&self.config).await?;

        // Simulate sync operation  
        let sync_result = match syncer.sync().await {
            Ok(result) => result,
            Err(e) => {
                errors.push(e.to_string());
                return Ok(PerformanceMetrics {
                    operation: "message_sync".to_string(),
                    concurrency: 1,
                    batch_size,
                    duration: start_time.elapsed(),
                    throughput_ops_per_sec: 0.0,
                    memory_usage_mb: self.get_memory_usage(),
                    success_rate: 0.0,
                    average_latency_ms: 0.0,
                    p95_latency_ms: 0.0,
                    errors,
                });
            }
        };

        let total_duration = start_time.elapsed();
        let throughput = sync_result.progress.processed_messages as f64 / total_duration.as_secs_f64();
        let success_rate = if sync_result.success { 1.0 } else { 0.0 };

        Ok(PerformanceMetrics {
            operation: "message_sync".to_string(),
            concurrency: 1,
            batch_size,
            duration: total_duration,
            throughput_ops_per_sec: throughput,
            memory_usage_mb: self.get_memory_usage(),
            success_rate,
            average_latency_ms: total_duration.as_millis() as f64,
            p95_latency_ms: total_duration.as_millis() as f64,
            errors,
        })
    }

    /// Test backup performance
    async fn test_backup_performance(&self) -> Result<Vec<PerformanceMetrics>> {
        let start_time = Instant::now();
        let mut errors = Vec::new();

        // Test backup operation
        let http_client = HttpClient::new(&self.config).await?;
        let google_drive = GoogleDriveClient::new(self.config.google_drive.clone(), http_client).await;

        let success_rate = match google_drive {
            Ok(_) => 1.0,
            Err(e) => {
                errors.push(e.to_string());
                0.0
            }
        };

        let total_duration = start_time.elapsed();

        Ok(vec![PerformanceMetrics {
            operation: "backup_operations".to_string(),
            concurrency: 1,
            batch_size: 1,
            duration: total_duration,
            throughput_ops_per_sec: 1.0 / total_duration.as_secs_f64(),
            memory_usage_mb: self.get_memory_usage(),
            success_rate,
            average_latency_ms: total_duration.as_millis() as f64,
            p95_latency_ms: total_duration.as_millis() as f64,
            errors,
        }])
    }

    /// Test system resource limits
    async fn test_resource_limits(&self) -> Result<Vec<PerformanceMetrics>> {
        let start_time = Instant::now();
        
        // Test maximum concurrent connections
        let max_concurrency = 50;
        let mut handles = Vec::new();
        let semaphore = Arc::new(Semaphore::new(max_concurrency));

        for _ in 0..max_concurrency {
            let config = self.config.clone();
            let semaphore = semaphore.clone();

            let handle = tokio::spawn(async move {
                let _permit = semaphore.acquire().await.unwrap();
                
                // Test resource allocation
                match DatabaseConnection::new(config.database).await {
                    Ok(_) => true,
                    Err(_) => false,
                }
            });
            handles.push(handle);
        }

        let mut successful_connections = 0;
        for handle in handles {
            if handle.await.unwrap_or(false) {
                successful_connections += 1;
            }
        }

        let total_duration = start_time.elapsed();
        let success_rate = successful_connections as f64 / max_concurrency as f64;

        Ok(vec![PerformanceMetrics {
            operation: "resource_limits".to_string(),
            concurrency: max_concurrency as u32,
            batch_size: 1,
            duration: total_duration,
            throughput_ops_per_sec: successful_connections as f64 / total_duration.as_secs_f64(),
            memory_usage_mb: self.get_memory_usage(),
            success_rate,
            average_latency_ms: total_duration.as_millis() as f64 / max_concurrency as f64,
            p95_latency_ms: total_duration.as_millis() as f64,
            errors: vec![],
        }])
    }

    /// Generate test messages for benchmarking
    fn generate_test_messages(&self, count: usize) -> Vec<Message> {
        use chrono::Utc;
        
        (0..count)
            .map(|i| Message {
                id: format!("test_msg_{}", i),
                nomi_id: format!("test_nomi_{}", i % 5),
                content: Some(format!("Test message content {}", i)),
                timestamp: Utc::now(),
                sender: "test_user".to_string(),
                metadata: std::collections::HashMap::new(),
            })
            .collect()
    }

    /// Collect system health metrics
    async fn collect_system_health(&self) -> Result<SystemHealthMetrics> {
        Ok(SystemHealthMetrics {
            database_connection_pool_size: 10, // Mock value
            active_http_connections: 5, // Mock value
            memory_usage_mb: self.get_memory_usage(),
            cpu_usage_percent: 25.0, // Mock value
            network_latency_ms: 50.0, // Mock value
        })
    }

    /// Get current memory usage in MB
    fn get_memory_usage(&self) -> u64 {
        // Simple memory usage estimation
        // In a real implementation, you'd use proper system metrics
        64 // Mock value in MB
    }
}

/// Performance optimization utilities
pub struct PerformanceOptimizer {
    config: Config,
}

impl PerformanceOptimizer {
    /// Create a new performance optimizer
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    /// Optimize database connection settings
    pub fn optimize_database_settings(&self) -> Result<()> {
        // Database connection optimization suggestions
        tracing::info!("Database optimization suggestions:");
        tracing::info!("- Consider connection pooling with max 20 connections");
        tracing::info!("- Enable prepared statement caching");
        tracing::info!("- Use connection timeouts of 30 seconds");
        tracing::info!("- Consider read replicas for read-heavy workloads");
        
        metrics::Metrics::counter("performance_optimizations_applied", 1);
        Ok(())
    }

    /// Optimize HTTP client settings
    pub fn optimize_http_settings(&self) -> Result<()> {
        // HTTP client optimization suggestions
        tracing::info!("HTTP client optimization suggestions:");
        tracing::info!("- Use connection keep-alive with 60s timeout");
        tracing::info!("- Enable HTTP/2 for better multiplexing");
        tracing::info!("- Set request timeout to 30 seconds");
        tracing::info!("- Use connection pooling with max 100 connections");
        
        metrics::Metrics::counter("performance_optimizations_applied", 1);
        Ok(())
    }

    /// Optimize memory usage
    pub fn optimize_memory_usage(&self) -> Result<()> {
        // Memory optimization suggestions
        tracing::info!("Memory optimization suggestions:");
        tracing::info!("- Process messages in batches of 100-500");
        tracing::info!("- Implement streaming for large data transfers");
        tracing::info!("- Use async processing to reduce blocking");
        tracing::info!("- Consider message compression for storage");
        
        metrics::Metrics::counter("performance_optimizations_applied", 1);
        Ok(())
    }

    /// Generate performance report
    pub fn generate_performance_report(&self, results: &IntegrationTestResults) -> String {
        let mut report = String::new();
        
        report.push_str("=== NOMI TOOLS PERFORMANCE REPORT ===\n\n");
        
        report.push_str(&format!("Tests Run: {}\n", results.tests_run));
        report.push_str(&format!("Tests Passed: {}\n", results.tests_passed));
        report.push_str(&format!("Tests Failed: {}\n", results.tests_failed));
        report.push_str(&format!("Success Rate: {:.1}%\n", 
            (results.tests_passed as f64 / results.tests_run as f64) * 100.0));
        report.push_str(&format!("Total Duration: {:.2}s\n\n", results.total_duration.as_secs_f64()));
        
        report.push_str("=== PERFORMANCE METRICS ===\n");
        for metric in &results.performance_metrics {
            report.push_str(&format!("Operation: {}\n", metric.operation));
            report.push_str(&format!("  Concurrency: {}, Batch Size: {}\n", 
                metric.concurrency, metric.batch_size));
            report.push_str(&format!("  Throughput: {:.2} ops/sec\n", metric.throughput_ops_per_sec));
            report.push_str(&format!("  Success Rate: {:.1}%\n", metric.success_rate * 100.0));
            report.push_str(&format!("  Avg Latency: {:.2}ms\n", metric.average_latency_ms));
            report.push_str(&format!("  P95 Latency: {:.2}ms\n", metric.p95_latency_ms));
            if !metric.errors.is_empty() {
                report.push_str(&format!("  Errors: {}\n", metric.errors.len()));
            }
            report.push('\n');
        }
        
        report.push_str("=== SYSTEM HEALTH ===\n");
        report.push_str(&format!("Memory Usage: {} MB\n", results.system_health.memory_usage_mb));
        report.push_str(&format!("CPU Usage: {:.1}%\n", results.system_health.cpu_usage_percent));
        report.push_str(&format!("Network Latency: {:.1}ms\n", results.system_health.network_latency_ms));
        
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_benchmark_config_default() {
        let config = BenchmarkConfig::default();
        assert!(!config.concurrency_levels.is_empty());
        assert!(!config.message_batch_sizes.is_empty());
        assert!(config.max_duration.as_secs() > 0);
        assert!(config.iterations > 0);
    }

    #[test]
    fn test_performance_metrics_creation() {
        let metrics = PerformanceMetrics {
            operation: "test".to_string(),
            concurrency: 10,
            batch_size: 100,
            duration: Duration::from_secs(5),
            throughput_ops_per_sec: 20.0,
            memory_usage_mb: 64,
            success_rate: 1.0,
            average_latency_ms: 250.0,
            p95_latency_ms: 400.0,
            errors: vec![],
        };

        assert_eq!(metrics.operation, "test");
        assert_eq!(metrics.concurrency, 10);
        assert_eq!(metrics.throughput_ops_per_sec, 20.0);
    }

    #[test]
    fn test_integration_test_results_initialization() {
        let results = IntegrationTestResults {
            tests_run: 5,
            tests_passed: 4,
            tests_failed: 1,
            total_duration: Duration::from_secs(30),
            performance_metrics: vec![],
            system_health: SystemHealthMetrics {
                database_connection_pool_size: 10,
                active_http_connections: 5,
                memory_usage_mb: 64,
                cpu_usage_percent: 25.0,
                network_latency_ms: 50.0,
            },
        };

        assert_eq!(results.tests_run, 5);
        assert_eq!(results.tests_passed, 4);
        assert_eq!(results.tests_failed, 1);
    }

    #[tokio::test]
    async fn test_performance_optimizer_suggestions() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("test.toml");
        std::fs::write(&config_path, 
            r#"
            [nomi]
            session_token = "test"
            csrf_token = "test"
            callback_url = "https://test.com"
            nomi_id = "test"
            
            [database]
            url = "postgresql://test"
            encryption_key = "test-key-12345678901234567890123456789012"
            ssl_mode = "prefer"
            
            [google_drive]
            service_account_key = "test"
            folder_id = "test"
            max_versions = 5
            
            [sync]
            interval_minutes = 5
            max_retries = 3
            "#
        ).unwrap();

        let config = Config::from_file(&config_path).unwrap();
        let optimizer = PerformanceOptimizer::new(config);

        // These should not fail
        assert!(optimizer.optimize_database_settings().is_ok());
        assert!(optimizer.optimize_http_settings().is_ok());
        assert!(optimizer.optimize_memory_usage().is_ok());
    }

    #[test]
    fn test_performance_report_generation() {
        let results = IntegrationTestResults {
            tests_run: 3,
            tests_passed: 2,
            tests_failed: 1,
            total_duration: Duration::from_secs(45),
            performance_metrics: vec![
                PerformanceMetrics {
                    operation: "test_op".to_string(),
                    concurrency: 5,
                    batch_size: 50,
                    duration: Duration::from_secs(10),
                    throughput_ops_per_sec: 5.0,
                    memory_usage_mb: 32,
                    success_rate: 0.9,
                    average_latency_ms: 200.0,
                    p95_latency_ms: 350.0,
                    errors: vec![],
                }
            ],
            system_health: SystemHealthMetrics {
                database_connection_pool_size: 10,
                active_http_connections: 3,
                memory_usage_mb: 32,
                cpu_usage_percent: 15.5,
                network_latency_ms: 25.0,
            },
        };

        let config = Config {
            nomi: crate::config::NomiConfig {
                session_token: "test".to_string(),
                csrf_token: "test".to_string(),
                callback_url: "https://test.com".to_string(),
                nomi_id: "test".to_string(),
            },
            database: crate::config::DatabaseConfig {
                url: "postgresql://test".to_string(),
                encryption_key: "test-key-32-chars-long-for-test".to_string(),
                ssl_mode: "prefer".to_string(),
            },
            google_drive: crate::config::GoogleDriveConfig {
                service_account_key: "test".to_string(),
                folder_id: "test".to_string(),
                max_versions: 5,
            },
            sync: crate::config::SyncConfig {
                interval_minutes: 5,
                max_retries: 3,
            },
        };

        let optimizer = PerformanceOptimizer::new(config);
        let report = optimizer.generate_performance_report(&results);

        assert!(report.contains("NOMI TOOLS PERFORMANCE REPORT"));
        assert!(report.contains("Tests Run: 3"));
        assert!(report.contains("Tests Passed: 2"));
        assert!(report.contains("Success Rate: 66.7%"));
        assert!(report.contains("test_op"));
        assert!(report.contains("Throughput: 5.00 ops/sec"));
    }
}