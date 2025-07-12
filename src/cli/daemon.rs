// ABOUTME: Daemon mode implementation with signal handling and scheduled synchronization
// ABOUTME: Provides long-running background sync with graceful shutdown and status monitoring

use std::path::PathBuf;
use std::time::Duration;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::signal;
use tokio::time::{interval, sleep};
use anyhow::{Result, Context, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::sync::MessageSyncer;
use crate::cli::output::OutputManager;

/// Daemon status information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub pid: u32,
    pub start_time: DateTime<Utc>,
    pub last_sync: Option<DateTime<Utc>>,
    pub next_sync: Option<DateTime<Utc>>,
    pub sync_count: u64,
    pub error_count: u64,
    pub status: DaemonState,
}

/// Daemon operational state
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum DaemonState {
    Starting,
    Running,
    Syncing,
    Idle,
    Stopping,
    Stopped,
    Error(String),
}

/// Daemon configuration
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub interval_minutes: u32,
    pub foreground: bool,
    pub pid_file: Option<PathBuf>,
    pub log_file: Option<PathBuf>,
    pub max_consecutive_errors: u32,
    pub error_backoff_seconds: u64,
}

/// Sync daemon that runs periodic synchronization
pub struct SyncDaemon {
    config: Config,
    daemon_config: DaemonConfig,
    output: OutputManager,
    status: Arc<std::sync::Mutex<DaemonStatus>>,
    shutdown_flag: Arc<AtomicBool>,
}

/// Daemon process manager
pub struct DaemonManager {
    config: DaemonConfig,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            interval_minutes: 5,
            foreground: false,
            pid_file: None,
            log_file: None,
            max_consecutive_errors: 5,
            error_backoff_seconds: 60,
        }
    }
}

impl SyncDaemon {
    /// Create new sync daemon
    pub fn new(
        config: Config,
        daemon_config: DaemonConfig,
        output: OutputManager,
    ) -> Self {
        let status = DaemonStatus {
            pid: std::process::id(),
            start_time: Utc::now(),
            last_sync: None,
            next_sync: None,
            sync_count: 0,
            error_count: 0,
            status: DaemonState::Starting,
        };

        Self {
            config,
            daemon_config,
            output,
            status: Arc::new(std::sync::Mutex::new(status)),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Start daemon execution
    pub async fn start(&mut self) -> Result<()> {
        self.output.info("Starting Nomi message sync daemon...");
        
        // Update status
        self.update_status(|s| {
            s.status = DaemonState::Running;
            s.next_sync = Some(Utc::now() + chrono::Duration::minutes(self.daemon_config.interval_minutes as i64));
        });

        // Create PID file if specified
        if let Some(pid_file) = &self.daemon_config.pid_file {
            self.create_pid_file(pid_file)?;
        }

        // Setup signal handlers
        let shutdown_flag = Arc::clone(&self.shutdown_flag);
        tokio::spawn(async move {
            Self::setup_signal_handlers(shutdown_flag).await;
        });

        // Run daemon loop
        self.run_daemon_loop().await?;

        // Cleanup
        self.cleanup().await?;

        Ok(())
    }

    /// Main daemon loop
    async fn run_daemon_loop(&mut self) -> Result<()> {
        let mut sync_interval = interval(Duration::from_secs(self.daemon_config.interval_minutes as u64 * 60));
        let mut consecutive_errors = 0;

        self.output.info(&format!(
            "Daemon running with {} minute sync interval (PID: {})",
            self.daemon_config.interval_minutes,
            std::process::id()
        ));

        // Skip the first tick which fires immediately
        sync_interval.tick().await;

        loop {
            tokio::select! {
                _ = sync_interval.tick() => {
                    if self.shutdown_flag.load(Ordering::Relaxed) {
                        break;
                    }

                    match self.perform_sync().await {
                        Ok(()) => {
                            consecutive_errors = 0;
                            self.update_status(|s| {
                                s.sync_count += 1;
                                s.last_sync = Some(Utc::now());
                                s.next_sync = Some(Utc::now() + chrono::Duration::minutes(self.daemon_config.interval_minutes as i64));
                                s.status = DaemonState::Idle;
                            });
                        }
                        Err(e) => {
                            consecutive_errors += 1;
                            self.output.error(&format!("Sync failed: {}", e));
                            
                            self.update_status(|s| {
                                s.error_count += 1;
                                s.status = DaemonState::Error(e.to_string());
                            });

                            // Check if we should stop due to too many errors
                            if consecutive_errors >= self.daemon_config.max_consecutive_errors {
                                self.output.error(&format!(
                                    "Too many consecutive errors ({}), stopping daemon",
                                    consecutive_errors
                                ));
                                break;
                            }

                            // Backoff on errors
                            self.output.info(&format!(
                                "Backing off for {} seconds due to error",
                                self.daemon_config.error_backoff_seconds
                            ));
                            sleep(Duration::from_secs(self.daemon_config.error_backoff_seconds)).await;
                        }
                    }
                }
                
                _ = self.wait_for_shutdown() => {
                    self.output.info("Received shutdown signal");
                    break;
                }
            }
        }

        Ok(())
    }

    /// Perform a single sync operation
    async fn perform_sync(&mut self) -> Result<()> {
        self.update_status(|s| s.status = DaemonState::Syncing);
        
        // Create syncer
        let syncer = MessageSyncer::new(&self.config).await
            .context("Failed to create message syncer")?;

        // Perform sync
        let result = syncer.sync().await
            .context("Synchronization failed")?;

        self.output.info(&format!(
            "Sync completed: {} messages processed",
            result.progress.processed_messages
        ));

        Ok(())
    }

    /// Setup signal handlers for graceful shutdown
    async fn setup_signal_handlers(shutdown_flag: Arc<AtomicBool>) {
        let mut sigterm = signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to setup SIGTERM handler");
        let mut sigint = signal::unix::signal(signal::unix::SignalKind::interrupt())
            .expect("Failed to setup SIGINT handler");

        tokio::select! {
            _ = sigterm.recv() => {
                println!("Received SIGTERM, initiating graceful shutdown...");
                shutdown_flag.store(true, Ordering::Relaxed);
            }
            _ = sigint.recv() => {
                println!("Received SIGINT, initiating graceful shutdown...");
                shutdown_flag.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Wait for shutdown signal
    async fn wait_for_shutdown(&self) {
        while !self.shutdown_flag.load(Ordering::Relaxed) {
            sleep(Duration::from_millis(100)).await;
        }
    }

    /// Update daemon status with a closure
    fn update_status<F>(&self, update_fn: F)
    where
        F: FnOnce(&mut DaemonStatus),
    {
        if let Ok(mut status) = self.status.lock() {
            update_fn(&mut *status);
        }
    }

    /// Get current daemon status
    pub fn get_status(&self) -> Result<DaemonStatus> {
        self.status.lock()
            .map(|s| s.clone())
            .map_err(|_| anyhow!("Failed to acquire status lock"))
    }

    /// Create PID file
    fn create_pid_file(&self, pid_file: &PathBuf) -> Result<()> {
        let pid = std::process::id();
        std::fs::write(pid_file, pid.to_string())
            .context("Failed to create PID file")?;
        self.output.verbose(&format!("Created PID file: {:?}", pid_file));
        Ok(())
    }

    /// Cleanup daemon resources
    async fn cleanup(&mut self) -> Result<()> {
        self.update_status(|s| s.status = DaemonState::Stopping);
        
        // Remove PID file
        if let Some(pid_file) = &self.daemon_config.pid_file {
            if pid_file.exists() {
                std::fs::remove_file(pid_file)
                    .context("Failed to remove PID file")?;
                self.output.verbose(&format!("Removed PID file: {:?}", pid_file));
            }
        }

        self.update_status(|s| s.status = DaemonState::Stopped);
        self.output.info("Daemon shutdown complete");
        
        Ok(())
    }
}

impl DaemonManager {
    /// Create new daemon manager
    pub fn new(config: DaemonConfig) -> Self {
        Self { config }
    }

    /// Start daemon process
    pub async fn start_daemon(&self, app_config: Config, output: OutputManager) -> Result<()> {
        if !self.config.foreground {
            return Err(anyhow!("Background daemon mode not yet implemented"));
        }

        // For now, run in foreground mode
        let mut daemon = SyncDaemon::new(app_config, self.config.clone(), output);
        daemon.start().await
    }

    /// Stop running daemon
    pub async fn stop_daemon(&self) -> Result<()> {
        if let Some(pid_file) = &self.config.pid_file {
            let pid = self.read_pid_file(pid_file)?;
            self.send_signal_to_process(pid, "TERM")?;
            Ok(())
        } else {
            Err(anyhow!("No PID file specified, cannot stop daemon"))
        }
    }

    /// Get daemon status
    pub async fn get_daemon_status(&self) -> Result<DaemonStatus> {
        if let Some(pid_file) = &self.config.pid_file {
            let pid = self.read_pid_file(pid_file)?;
            
            // Check if process is running
            if self.is_process_running(pid)? {
                // In a real implementation, would communicate with daemon to get status
                Ok(DaemonStatus {
                    pid,
                    start_time: Utc::now(), // Would get from daemon
                    last_sync: None,
                    next_sync: None,
                    sync_count: 0,
                    error_count: 0,
                    status: DaemonState::Running,
                })
            } else {
                Err(anyhow!("Daemon process not running"))
            }
        } else {
            Err(anyhow!("No PID file specified"))
        }
    }

    /// Read PID from file
    fn read_pid_file(&self, pid_file: &PathBuf) -> Result<u32> {
        let pid_str = std::fs::read_to_string(pid_file)
            .context("Failed to read PID file")?;
        pid_str.trim().parse::<u32>()
            .context("Invalid PID in file")
    }

    /// Check if process is running
    fn is_process_running(&self, pid: u32) -> Result<bool> {
        // Simple check using kill -0
        let output = std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .output()
            .context("Failed to check process status")?;
        
        Ok(output.status.success())
    }

    /// Send signal to process
    fn send_signal_to_process(&self, pid: u32, signal: &str) -> Result<()> {
        let output = std::process::Command::new("kill")
            .arg(format!("-{}", signal))
            .arg(pid.to_string())
            .output()
            .context("Failed to send signal to process")?;
        
        if !output.status.success() {
            return Err(anyhow!("Failed to send {} signal to process {}", signal, pid));
        }
        
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use std::sync::Arc;
    use crate::config::{NomiConfig, DatabaseConfig, GoogleDriveConfig, SyncConfig};
    use crate::cli::args::OutputFormat;

    fn create_test_config() -> Config {
        Config {
            nomi: NomiConfig {
                session_token: "test".to_string(),
                csrf_token: "test".to_string(),
                callback_url: "https://test.com".to_string(),
                nomi_id: "test".to_string(),
            },
            database: DatabaseConfig {
                url: "postgresql://test".to_string(),
                encryption_key: "test-key-12345678901234567890123456789012".to_string(),
                ssl_mode: "prefer".to_string(),
            },
            google_drive: GoogleDriveConfig {
                service_account_key: "test".to_string(),
                folder_id: "test".to_string(),
                max_versions: 5,
            },
            sync: SyncConfig {
                interval_minutes: 5,
                max_retries: 3,
            },
        }
    }

    #[test]
    fn test_daemon_config_default() {
        let config = DaemonConfig::default();
        assert_eq!(config.interval_minutes, 5);
        assert!(!config.foreground);
        assert!(config.pid_file.is_none());
        assert_eq!(config.max_consecutive_errors, 5);
        assert_eq!(config.error_backoff_seconds, 60);
    }

    #[test]
    fn test_daemon_status_creation() {
        let status = DaemonStatus {
            pid: 12345,
            start_time: Utc::now(),
            last_sync: None,
            next_sync: None,
            sync_count: 0,
            error_count: 0,
            status: DaemonState::Starting,
        };

        assert_eq!(status.pid, 12345);
        assert_eq!(status.sync_count, 0);
        assert_eq!(status.status, DaemonState::Starting);
    }

    #[test]
    fn test_daemon_state_variants() {
        assert_eq!(DaemonState::Starting, DaemonState::Starting);
        assert_eq!(DaemonState::Running, DaemonState::Running);
        assert_eq!(DaemonState::Syncing, DaemonState::Syncing);
        assert_eq!(DaemonState::Idle, DaemonState::Idle);
        assert_eq!(DaemonState::Stopping, DaemonState::Stopping);
        assert_eq!(DaemonState::Stopped, DaemonState::Stopped);
        
        let error_state = DaemonState::Error("test error".to_string());
        match error_state {
            DaemonState::Error(msg) => assert_eq!(msg, "test error"),
            _ => panic!("Expected Error state"),
        }
    }

    #[test]
    fn test_sync_daemon_creation() {
        let config = create_test_config();
        let daemon_config = DaemonConfig::default();
        let output = OutputManager::new(OutputFormat::Table, false, false);
        
        let daemon = SyncDaemon::new(config, daemon_config, output);
        let status = daemon.get_status().unwrap();
        
        assert_eq!(status.status, DaemonState::Starting);
        assert_eq!(status.sync_count, 0);
        assert_eq!(status.error_count, 0);
    }

    #[test]
    fn test_daemon_manager_creation() {
        let config = DaemonConfig::default();
        let manager = DaemonManager::new(config);
        
        // Just verify it was created successfully
        assert!(manager.config.interval_minutes > 0);
    }

    #[test]
    fn test_pid_file_operations() {
        let temp_dir = TempDir::new().unwrap();
        let pid_file = temp_dir.path().join("test.pid");
        
        let config = create_test_config();
        let daemon_config = DaemonConfig {
            pid_file: Some(pid_file.clone()),
            ..DaemonConfig::default()
        };
        let output = OutputManager::new(OutputFormat::Table, false, true);
        
        let daemon = SyncDaemon::new(config, daemon_config, output);
        
        // Test PID file creation
        daemon.create_pid_file(&pid_file).unwrap();
        assert!(pid_file.exists());
        
        // Verify PID content
        let content = std::fs::read_to_string(&pid_file).unwrap();
        let pid: u32 = content.trim().parse().unwrap();
        assert_eq!(pid, std::process::id());
    }

    #[test]
    fn test_daemon_status_update() {
        let config = create_test_config();
        let daemon_config = DaemonConfig::default();
        let output = OutputManager::new(OutputFormat::Table, false, true);
        
        let daemon = SyncDaemon::new(config, daemon_config, output);
        
        // Test status update
        daemon.update_status(|s| {
            s.status = DaemonState::Running;
            s.sync_count = 5;
        });
        
        let status = daemon.get_status().unwrap();
        assert_eq!(status.status, DaemonState::Running);
        assert_eq!(status.sync_count, 5);
    }

    #[test]
    fn test_daemon_status_serialization() {
        let status = DaemonStatus {
            pid: 12345,
            start_time: Utc::now(),
            last_sync: Some(Utc::now()),
            next_sync: Some(Utc::now()),
            sync_count: 10,
            error_count: 2,
            status: DaemonState::Running,
        };

        let json = serde_json::to_string(&status).unwrap();
        let parsed: DaemonStatus = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.pid, status.pid);
        assert_eq!(parsed.sync_count, status.sync_count);
        assert_eq!(parsed.error_count, status.error_count);
        assert_eq!(parsed.status, status.status);
    }

    #[test]
    fn test_daemon_config_with_custom_values() {
        let temp_dir = TempDir::new().unwrap();
        let pid_file = temp_dir.path().join("daemon.pid");
        let log_file = temp_dir.path().join("daemon.log");
        
        let config = DaemonConfig {
            interval_minutes: 15,
            foreground: true,
            pid_file: Some(pid_file.clone()),
            log_file: Some(log_file.clone()),
            max_consecutive_errors: 10,
            error_backoff_seconds: 120,
        };

        assert_eq!(config.interval_minutes, 15);
        assert!(config.foreground);
        assert_eq!(config.pid_file, Some(pid_file));
        assert_eq!(config.log_file, Some(log_file));
        assert_eq!(config.max_consecutive_errors, 10);
        assert_eq!(config.error_backoff_seconds, 120);
    }

    #[tokio::test]
    async fn test_daemon_shutdown_flag() {
        let config = create_test_config();
        let daemon_config = DaemonConfig::default();
        let output = OutputManager::new(OutputFormat::Table, false, true);
        
        let daemon = SyncDaemon::new(config, daemon_config, output);
        
        // Initially should not be shutdown
        assert!(!daemon.shutdown_flag.load(Ordering::Relaxed));
        
        // Set shutdown flag
        daemon.shutdown_flag.store(true, Ordering::Relaxed);
        assert!(daemon.shutdown_flag.load(Ordering::Relaxed));
    }

    #[test]
    fn test_daemon_manager_pid_operations() {
        let temp_dir = TempDir::new().unwrap();
        let pid_file = temp_dir.path().join("test.pid");
        
        let config = DaemonConfig {
            pid_file: Some(pid_file.clone()),
            ..DaemonConfig::default()
        };
        
        let manager = DaemonManager::new(config);
        
        // Write a test PID
        std::fs::write(&pid_file, "12345").unwrap();
        
        // Test reading PID
        let pid = manager.read_pid_file(&pid_file).unwrap();
        assert_eq!(pid, 12345);
    }
}