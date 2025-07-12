// ABOUTME: Performance metrics collection and monitoring for system health tracking
// ABOUTME: Tracks sync performance, error rates, resource usage, and operational metrics

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use serde::{Serialize, Deserialize};

/// Global metrics collector instance
static METRICS: once_cell::sync::Lazy<Arc<Mutex<MetricsCollector>>> = 
    once_cell::sync::Lazy::new(|| Arc::new(Mutex::new(MetricsCollector::new())));

/// Metrics collector for tracking application performance
#[derive(Debug)]
pub struct MetricsCollector {
    counters: HashMap<String, u64>,
    gauges: HashMap<String, f64>,
    histograms: HashMap<String, Vec<Duration>>,
    start_time: Instant,
    last_reset: Instant,
}

/// Metrics snapshot for reporting
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsSnapshot {
    pub timestamp: u64,
    pub uptime_seconds: u64,
    pub counters: HashMap<String, u64>,
    pub gauges: HashMap<String, f64>,
    pub histograms: HashMap<String, HistogramStats>,
    pub system_metrics: SystemMetrics,
}

/// Histogram statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistogramStats {
    pub count: u64,
    pub min: Duration,
    pub max: Duration,
    pub mean: Duration,
    pub p50: Duration,
    pub p95: Duration,
    pub p99: Duration,
}

/// System resource metrics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemMetrics {
    pub memory_usage_mb: f64,
    pub cpu_usage_percent: f64,
    pub disk_usage_percent: f64,
    pub network_connections: u32,
}

impl MetricsCollector {
    /// Create new metrics collector
    pub fn new() -> Self {
        Self {
            counters: HashMap::new(),
            gauges: HashMap::new(),
            histograms: HashMap::new(),
            start_time: Instant::now(),
            last_reset: Instant::now(),
        }
    }
    
    /// Increment a counter metric
    pub fn increment_counter(&mut self, name: &str, value: u64) {
        *self.counters.entry(name.to_string()).or_insert(0) += value;
    }
    
    /// Set a gauge metric
    pub fn set_gauge(&mut self, name: &str, value: f64) {
        self.gauges.insert(name.to_string(), value);
    }
    
    /// Record a histogram value
    pub fn record_histogram(&mut self, name: &str, duration: Duration) {
        self.histograms.entry(name.to_string()).or_insert_with(Vec::new).push(duration);
    }
    
    /// Get current metrics snapshot
    pub fn snapshot(&self) -> MetricsSnapshot {
        let uptime = self.start_time.elapsed();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        
        let histograms = self.histograms.iter()
            .map(|(name, values)| (name.clone(), calculate_histogram_stats(values)))
            .collect();
        
        MetricsSnapshot {
            timestamp,
            uptime_seconds: uptime.as_secs(),
            counters: self.counters.clone(),
            gauges: self.gauges.clone(),
            histograms,
            system_metrics: collect_system_metrics(),
        }
    }
    
    /// Reset metrics (useful for periodic reporting)
    pub fn reset(&mut self) {
        self.counters.clear();
        self.histograms.clear();
        // Keep gauges as they represent current state
        self.last_reset = Instant::now();
    }
}

/// Calculate histogram statistics from duration values
fn calculate_histogram_stats(values: &[Duration]) -> HistogramStats {
    if values.is_empty() {
        return HistogramStats {
            count: 0,
            min: Duration::ZERO,
            max: Duration::ZERO,
            mean: Duration::ZERO,
            p50: Duration::ZERO,
            p95: Duration::ZERO,
            p99: Duration::ZERO,
        };
    }
    
    let mut sorted = values.to_vec();
    sorted.sort();
    
    let count = sorted.len() as u64;
    let min = sorted[0];
    let max = sorted[sorted.len() - 1];
    
    let sum: Duration = sorted.iter().sum();
    let mean = sum / sorted.len() as u32;
    
    let p50 = percentile(&sorted, 50.0);
    let p95 = percentile(&sorted, 95.0);
    let p99 = percentile(&sorted, 99.0);
    
    HistogramStats {
        count,
        min,
        max,
        mean,
        p50,
        p95,
        p99,
    }
}

/// Calculate percentile from sorted duration values
fn percentile(sorted_values: &[Duration], percentile: f64) -> Duration {
    if sorted_values.is_empty() {
        return Duration::ZERO;
    }
    
    let index = (percentile / 100.0 * (sorted_values.len() - 1) as f64).round() as usize;
    let index = index.min(sorted_values.len() - 1);
    sorted_values[index]
}

/// Collect system resource metrics
fn collect_system_metrics() -> SystemMetrics {
    // In a real implementation, this would collect actual system metrics
    // For now, return placeholder values
    SystemMetrics {
        memory_usage_mb: get_memory_usage(),
        cpu_usage_percent: get_cpu_usage(),
        disk_usage_percent: get_disk_usage(),
        network_connections: get_network_connections(),
    }
}

/// Get current memory usage in MB
fn get_memory_usage() -> f64 {
    // Placeholder implementation
    // In real code, would use system APIs or /proc/meminfo
    128.0 // MB
}

/// Get current CPU usage percentage
fn get_cpu_usage() -> f64 {
    // Placeholder implementation
    // In real code, would calculate from /proc/stat or similar
    15.5 // Percent
}

/// Get current disk usage percentage
fn get_disk_usage() -> f64 {
    // Placeholder implementation
    // In real code, would use statvfs or similar
    45.2 // Percent
}

/// Get number of network connections
fn get_network_connections() -> u32 {
    // Placeholder implementation
    // In real code, would parse /proc/net/tcp or similar
    12
}

/// Initialize metrics system
pub fn init_metrics() -> Result<(), crate::logging::LoggingError> {
    // Initialize global metrics collector
    let _metrics = METRICS.clone();
    
    tracing::info!("Metrics system initialized");
    Ok(())
}

/// Public API for recording metrics
pub struct Metrics;

impl Metrics {
    /// Increment a counter
    pub fn counter(name: &str, value: u64) {
        if let Ok(mut metrics) = METRICS.lock() {
            metrics.increment_counter(name, value);
        }
    }
    
    /// Set a gauge value
    pub fn gauge(name: &str, value: f64) {
        if let Ok(mut metrics) = METRICS.lock() {
            metrics.set_gauge(name, value);
        }
    }
    
    /// Record a timing histogram
    pub fn histogram(name: &str, duration: Duration) {
        if let Ok(mut metrics) = METRICS.lock() {
            metrics.record_histogram(name, duration);
        }
    }
    
    /// Get current metrics snapshot
    pub fn snapshot() -> Option<MetricsSnapshot> {
        METRICS.lock().ok().map(|metrics| metrics.snapshot())
    }
    
    /// Reset accumulated metrics
    pub fn reset() {
        if let Ok(mut metrics) = METRICS.lock() {
            metrics.reset();
        }
    }
}

/// Timer helper for measuring operation durations
pub struct Timer {
    name: String,
    start: Instant,
}

impl Timer {
    /// Start a new timer
    pub fn start(name: &str) -> Self {
        Self {
            name: name.to_string(),
            start: Instant::now(),
        }
    }
    
    /// Stop timer and record the duration
    pub fn stop(self) {
        let duration = self.start.elapsed();
        Metrics::histogram(&self.name, duration);
    }
}

/// Macro for timing code blocks
#[macro_export]
macro_rules! time_operation {
    ($name:expr, $code:block) => {
        {
            let timer = $crate::logging::metrics::Timer::start($name);
            let result = $code;
            timer.stop();
            result
        }
    };
}

/// Common metric names as constants
pub mod metric_names {
    pub const SYNC_DURATION: &str = "sync.duration";
    pub const SYNC_SUCCESS: &str = "sync.success";
    pub const SYNC_ERROR: &str = "sync.error";
    pub const MESSAGES_PROCESSED: &str = "messages.processed";
    pub const MESSAGES_NEW: &str = "messages.new";
    pub const MESSAGES_UPDATED: &str = "messages.updated";
    pub const MESSAGES_SKIPPED: &str = "messages.skipped";
    
    pub const DB_QUERY_DURATION: &str = "db.query.duration";
    pub const DB_CONNECTION_COUNT: &str = "db.connections.active";
    pub const DB_ERROR: &str = "db.error";
    
    pub const API_REQUEST_DURATION: &str = "api.request.duration";
    pub const API_REQUEST_SUCCESS: &str = "api.request.success";
    pub const API_REQUEST_ERROR: &str = "api.request.error";
    pub const API_RATE_LIMIT: &str = "api.rate_limit";
    
    pub const BACKUP_DURATION: &str = "backup.duration";
    pub const BACKUP_SUCCESS: &str = "backup.success";
    pub const BACKUP_ERROR: &str = "backup.error";
    pub const BACKUP_SIZE_BYTES: &str = "backup.size_bytes";
    
    pub const EXPORT_DURATION: &str = "export.duration";
    pub const EXPORT_SUCCESS: &str = "export.success";
    pub const EXPORT_ERROR: &str = "export.error";
    pub const EXPORT_RECORDS: &str = "export.records";
    
    pub const HEALTH_CHECK_DURATION: &str = "health_check.duration";
    pub const HEALTH_CHECK_SUCCESS: &str = "health_check.success";
    pub const HEALTH_CHECK_ERROR: &str = "health_check.error";
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;
    
    #[test]
    fn test_metrics_collector_creation() {
        let collector = MetricsCollector::new();
        
        assert!(collector.counters.is_empty());
        assert!(collector.gauges.is_empty());
        assert!(collector.histograms.is_empty());
    }
    
    #[test]
    fn test_counter_operations() {
        let mut collector = MetricsCollector::new();
        
        collector.increment_counter("test_counter", 5);
        collector.increment_counter("test_counter", 3);
        
        assert_eq!(collector.counters.get("test_counter"), Some(&8));
    }
    
    #[test]
    fn test_gauge_operations() {
        let mut collector = MetricsCollector::new();
        
        collector.set_gauge("test_gauge", 42.5);
        collector.set_gauge("test_gauge", 100.0);
        
        assert_eq!(collector.gauges.get("test_gauge"), Some(&100.0));
    }
    
    #[test]
    fn test_histogram_operations() {
        let mut collector = MetricsCollector::new();
        
        collector.record_histogram("test_histogram", Duration::from_millis(100));
        collector.record_histogram("test_histogram", Duration::from_millis(200));
        collector.record_histogram("test_histogram", Duration::from_millis(150));
        
        let values = collector.histograms.get("test_histogram").unwrap();
        assert_eq!(values.len(), 3);
    }
    
    #[test]
    fn test_histogram_stats_calculation() {
        let values = vec![
            Duration::from_millis(100),
            Duration::from_millis(200),
            Duration::from_millis(150),
            Duration::from_millis(300),
            Duration::from_millis(250),
        ];
        
        let stats = calculate_histogram_stats(&values);
        
        assert_eq!(stats.count, 5);
        assert_eq!(stats.min, Duration::from_millis(100));
        assert_eq!(stats.max, Duration::from_millis(300));
        assert!(stats.mean > Duration::from_millis(180));
        assert!(stats.mean < Duration::from_millis(220));
    }
    
    #[test]
    fn test_percentile_calculation() {
        let values = vec![
            Duration::from_millis(10),
            Duration::from_millis(20),
            Duration::from_millis(30),
            Duration::from_millis(40),
            Duration::from_millis(50),
        ];
        
        assert_eq!(percentile(&values, 0.0), Duration::from_millis(10));
        assert_eq!(percentile(&values, 50.0), Duration::from_millis(30));
        assert_eq!(percentile(&values, 100.0), Duration::from_millis(50));
    }
    
    #[test]
    fn test_metrics_snapshot() {
        let mut collector = MetricsCollector::new();
        
        collector.increment_counter("test_counter", 10);
        collector.set_gauge("test_gauge", 25.5);
        collector.record_histogram("test_histogram", Duration::from_millis(100));
        
        let snapshot = collector.snapshot();
        
        assert_eq!(snapshot.counters.get("test_counter"), Some(&10));
        assert_eq!(snapshot.gauges.get("test_gauge"), Some(&25.5));
        assert!(snapshot.histograms.contains_key("test_histogram"));
        assert!(snapshot.uptime_seconds >= 0);
    }
    
    #[test]
    fn test_metrics_reset() {
        let mut collector = MetricsCollector::new();
        
        collector.increment_counter("test_counter", 10);
        collector.set_gauge("test_gauge", 25.5);
        collector.record_histogram("test_histogram", Duration::from_millis(100));
        
        collector.reset();
        
        assert!(collector.counters.is_empty());
        assert!(collector.histograms.is_empty());
        // Gauges should be preserved
        assert!(!collector.gauges.is_empty());
    }
    
    #[test]
    fn test_global_metrics_api() {
        // Test the global Metrics API
        Metrics::counter("test_api_counter", 5);
        Metrics::gauge("test_api_gauge", 15.5);
        Metrics::histogram("test_api_histogram", Duration::from_millis(50));
        
        let snapshot = Metrics::snapshot();
        assert!(snapshot.is_some());
        
        if let Some(snapshot) = snapshot {
            assert!(snapshot.counters.get("test_api_counter").is_some());
            assert!(snapshot.gauges.get("test_api_gauge").is_some());
            assert!(snapshot.histograms.get("test_api_histogram").is_some());
        }
    }
    
    #[test]
    fn test_timer() {
        let timer = Timer::start("test_timer");
        thread::sleep(Duration::from_millis(10));
        timer.stop();
        
        // Timer should have recorded a histogram value
        let snapshot = Metrics::snapshot();
        assert!(snapshot.is_some());
        
        if let Some(snapshot) = snapshot {
            assert!(snapshot.histograms.get("test_timer").is_some());
        }
    }
    
    #[test]
    fn test_time_operation_macro() {
        let result = time_operation!("test_macro_timer", {
            thread::sleep(Duration::from_millis(5));
            42
        });
        
        assert_eq!(result, 42);
        
        // Should have recorded timing
        let snapshot = Metrics::snapshot();
        assert!(snapshot.is_some());
    }
    
    #[test]
    fn test_system_metrics_collection() {
        let metrics = collect_system_metrics();
        
        assert!(metrics.memory_usage_mb >= 0.0);
        assert!(metrics.cpu_usage_percent >= 0.0);
        assert!(metrics.disk_usage_percent >= 0.0);
        assert!(metrics.network_connections >= 0);
    }
    
    #[test]
    fn test_empty_histogram_stats() {
        let stats = calculate_histogram_stats(&[]);
        
        assert_eq!(stats.count, 0);
        assert_eq!(stats.min, Duration::ZERO);
        assert_eq!(stats.max, Duration::ZERO);
        assert_eq!(stats.mean, Duration::ZERO);
    }
    
    #[test]
    fn test_metric_names_constants() {
        // Test that all metric name constants are defined
        assert!(!metric_names::SYNC_DURATION.is_empty());
        assert!(!metric_names::DB_QUERY_DURATION.is_empty());
        assert!(!metric_names::API_REQUEST_DURATION.is_empty());
        assert!(!metric_names::BACKUP_DURATION.is_empty());
        assert!(!metric_names::EXPORT_DURATION.is_empty());
        assert!(!metric_names::HEALTH_CHECK_DURATION.is_empty());
    }
}