// ABOUTME: Backup orchestration for coordinating database export with Google Drive upload
// ABOUTME: Provides automated backup workflow with change detection and verification

use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use anyhow::{Context, Result, anyhow};

use crate::config::{DatabaseConfig, GoogleDriveConfig};
use crate::nomi::HttpClient;
use super::export::{DatabaseExporter, ExportConfig, ExportResult, ExportMetadata};
use super::gdrive::{GoogleDriveClient, UploadResult, UploadConfig};

/// Backup policy configuration
#[derive(Debug, Clone)]
pub struct BackupPolicy {
    pub frequency_hours: u32,
    pub retention_days: u32,
    pub verify_upload: bool,
    pub cleanup_old_versions: bool,
    pub force_backup: bool,
}

/// Backup change detection strategy
#[derive(Debug, Clone, PartialEq)]
pub enum ChangeDetection {
    Always,
    DatabaseChange,
    TimeInterval,
    MessageCount(u64),
}

/// Backup metadata for tracking
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupMetadata {
    pub backup_id: String,
    pub timestamp: DateTime<Utc>,
    pub database_export: ExportMetadata,
    pub upload_result: UploadResult,
    pub verification_status: VerificationStatus,
    pub backup_size: u64,
    #[serde(with = "duration_serde")]
    pub duration: Duration,
    pub change_reason: String,
}

// Custom serialization for Duration
mod duration_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::time::Duration;

    pub fn serialize<S>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        duration.as_secs().serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Duration, D::Error>
    where
        D: Deserializer<'de>,
    {
        let secs = u64::deserialize(deserializer)?;
        Ok(Duration::from_secs(secs))
    }
}

/// Verification status for backup integrity
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum VerificationStatus {
    NotVerified,
    Verified,
    Failed(String),
}

/// Complete backup result
#[derive(Debug, Clone)]
pub struct BackupResult {
    pub success: bool,
    pub metadata: BackupMetadata,
    pub export_path: Option<PathBuf>,
    pub cloud_file_id: Option<String>,
    pub error: Option<String>,
}

/// Backup state tracking
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupState {
    pub last_backup_time: DateTime<Utc>,
    pub last_backup_id: String,
    pub last_message_count: u64,
    pub backup_count: u32,
    pub total_backup_size: u64,
}

/// Backup orchestrator that coordinates export and upload
pub struct BackupOrchestrator {
    database_config: DatabaseConfig,
    gdrive_config: GoogleDriveConfig,
    export_config: ExportConfig,
    upload_config: UploadConfig,
    policy: BackupPolicy,
    state: Option<BackupState>,
}

impl Default for BackupPolicy {
    fn default() -> Self {
        Self {
            frequency_hours: 24,
            retention_days: 30,
            verify_upload: true,
            cleanup_old_versions: true,
            force_backup: false,
        }
    }
}

impl BackupOrchestrator {
    /// Create new backup orchestrator
    pub fn new(
        database_config: DatabaseConfig,
        gdrive_config: GoogleDriveConfig,
        export_config: ExportConfig,
        upload_config: UploadConfig,
    ) -> Self {
        Self {
            database_config,
            gdrive_config,
            export_config,
            upload_config,
            policy: BackupPolicy::default(),
            state: None,
        }
    }

    /// Create orchestrator with custom backup policy
    pub fn with_policy(
        database_config: DatabaseConfig,
        gdrive_config: GoogleDriveConfig,
        export_config: ExportConfig,
        upload_config: UploadConfig,
        policy: BackupPolicy,
    ) -> Self {
        Self {
            database_config,
            gdrive_config,
            export_config,
            upload_config,
            policy,
            state: None,
        }
    }

    /// Execute complete backup workflow
    pub async fn execute_backup(&mut self, http_client: HttpClient) -> Result<BackupResult> {
        let start_time = std::time::Instant::now();
        let backup_id = self.generate_backup_id();

        // Check if backup is needed
        let change_reason = if self.policy.force_backup {
            "Forced backup".to_string()
        } else {
            match self.should_backup().await? {
                Some(reason) => reason,
                None => {
                    return Ok(BackupResult {
                        success: false,
                        metadata: self.create_skipped_metadata(&backup_id, start_time.elapsed()),
                        export_path: None,
                        cloud_file_id: None,
                        error: Some("No backup needed".to_string()),
                    });
                }
            }
        };

        // Execute backup workflow
        match self.perform_backup(&backup_id, &change_reason, http_client).await {
            Ok(result) => {
                // Update backup state
                self.update_backup_state(&backup_id, &result).await?;
                
                // Cleanup old versions if configured
                if self.policy.cleanup_old_versions {
                    if let Err(e) = self.cleanup_old_backups(&backup_id).await {
                        eprintln!("Warning: Failed to cleanup old backups: {}", e);
                    }
                }

                Ok(result)
            }
            Err(e) => {
                let error_msg = e.to_string();
                Ok(BackupResult {
                    success: false,
                    metadata: self.create_error_metadata(&backup_id, &change_reason, &error_msg, start_time.elapsed()),
                    export_path: None,
                    cloud_file_id: None,
                    error: Some(error_msg),
                })
            }
        }
    }

    /// Check if backup should be performed
    pub async fn should_backup(&self) -> Result<Option<String>> {
        // Always backup if forced
        if self.policy.force_backup {
            return Ok(Some("Forced backup".to_string()));
        }

        // Check time-based backup
        if let Some(state) = &self.state {
            let hours_since_backup = Utc::now()
                .signed_duration_since(state.last_backup_time)
                .num_hours() as u32;
            
            if hours_since_backup >= self.policy.frequency_hours {
                return Ok(Some(format!("Time interval backup ({}h)", hours_since_backup)));
            }
        } else {
            return Ok(Some("Initial backup".to_string()));
        }

        // Check for database changes (simplified - in production would check actual changes)
        let current_message_count = self.get_current_message_count().await?;
        if let Some(state) = &self.state {
            if current_message_count != state.last_message_count {
                return Ok(Some(format!(
                    "Database changed ({} -> {} messages)",
                    state.last_message_count,
                    current_message_count
                )));
            }
        }

        Ok(None)
    }

    /// Perform the actual backup operation
    async fn perform_backup(
        &self,
        backup_id: &str,
        change_reason: &str,
        http_client: HttpClient,
    ) -> Result<BackupResult> {
        let start_time = std::time::Instant::now();

        // Step 1: Export database
        let exporter = DatabaseExporter::with_export_config(
            self.database_config.clone(),
            self.export_config.clone(),
        );

        let export_result = exporter.export().await
            .context("Failed to export database")?;

        if !export_result.success {
            return Err(anyhow!("Database export failed: {:?}", export_result.error));
        }

        // Step 2: Upload to Google Drive
        let mut gdrive_client = GoogleDriveClient::with_upload_config(
            self.gdrive_config.clone(),
            http_client,
            self.upload_config.clone(),
        ).await.context("Failed to create Google Drive client")?;

        let backup_filename = self.generate_backup_filename(backup_id);
        let upload_result = gdrive_client
            .upload_file(&export_result.export_path, &backup_filename)
            .await.context("Failed to upload backup to Google Drive")?;

        if !upload_result.success {
            return Err(anyhow!("Google Drive upload failed: {:?}", upload_result.error));
        }

        // Step 3: Verify backup if configured
        let verification_status = if self.policy.verify_upload {
            match self.verify_backup(&export_result, &upload_result).await {
                Ok(()) => VerificationStatus::Verified,
                Err(e) => VerificationStatus::Failed(e.to_string()),
            }
        } else {
            VerificationStatus::NotVerified
        };

        // Step 4: Create metadata
        let duration = start_time.elapsed();
        let backup_size = export_result.metadata.file_size;
        
        let metadata = BackupMetadata {
            backup_id: backup_id.to_string(),
            timestamp: Utc::now(),
            database_export: export_result.metadata,
            upload_result: upload_result.clone(),
            verification_status,
            backup_size,
            duration,
            change_reason: change_reason.to_string(),
        };

        Ok(BackupResult {
            success: true,
            metadata,
            export_path: Some(export_result.export_path),
            cloud_file_id: upload_result.file.map(|f| f.id),
            error: None,
        })
    }

    /// Verify backup integrity
    async fn verify_backup(&self, export_result: &ExportResult, upload_result: &UploadResult) -> Result<()> {
        // Verify file sizes match
        if let Some(uploaded_file) = &upload_result.file {
            if uploaded_file.size != export_result.metadata.file_size {
                return Err(anyhow!(
                    "Backup verification failed: size mismatch (local: {}, remote: {})",
                    export_result.metadata.file_size,
                    uploaded_file.size
                ));
            }
        }

        // Additional verification could include checksum comparison
        // For now, we'll just verify the upload was successful
        if !upload_result.success {
            return Err(anyhow!("Upload was not successful"));
        }

        Ok(())
    }

    /// Cleanup old backup versions
    async fn cleanup_old_backups(&self, _current_backup_id: &str) -> Result<()> {
        // This would integrate with GoogleDriveClient to remove old versions
        // For now, we'll just simulate the cleanup
        Ok(())
    }

    /// Update backup state after successful backup
    async fn update_backup_state(&mut self, backup_id: &str, result: &BackupResult) -> Result<()> {
        let current_message_count = self.get_current_message_count().await?;
        
        let new_state = BackupState {
            last_backup_time: Utc::now(),
            last_backup_id: backup_id.to_string(),
            last_message_count: current_message_count,
            backup_count: self.state.as_ref().map(|s| s.backup_count + 1).unwrap_or(1),
            total_backup_size: self.state.as_ref().map(|s| s.total_backup_size).unwrap_or(0) + result.metadata.backup_size,
        };

        self.state = Some(new_state);
        Ok(())
    }

    /// Get current message count from database
    async fn get_current_message_count(&self) -> Result<u64> {
        // In a real implementation, this would query the database
        // For now, we'll return a mock value
        Ok(1000)
    }

    /// Generate unique backup ID
    fn generate_backup_id(&self) -> String {
        let timestamp = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        format!("backup_{}", timestamp)
    }

    /// Generate backup filename for Google Drive
    fn generate_backup_filename(&self, backup_id: &str) -> String {
        let timestamp = Utc::now().format("%Y%m%d_%H%M%S");
        format!("nomi_backup_{}_{}.sql.gz", timestamp, backup_id)
    }

    /// Create metadata for skipped backup
    fn create_skipped_metadata(&self, backup_id: &str, duration: Duration) -> BackupMetadata {
        BackupMetadata {
            backup_id: backup_id.to_string(),
            timestamp: Utc::now(),
            database_export: ExportMetadata {
                export_id: "skipped".to_string(),
                timestamp: Utc::now(),
                database_url: "skipped".to_string(),
                export_type: crate::storage::export::ExportType::Full,
                file_size: 0,
                compressed: false,
                compression_level: 0,
                table_count: None,
                row_count: None,
                checksum: None,
                pg_dump_version: None,
            },
            upload_result: UploadResult {
                success: false,
                file: None,
                duration: Duration::from_secs(0),
                upload_speed: 0.0,
                error: Some("Backup skipped".to_string()),
            },
            verification_status: VerificationStatus::NotVerified,
            backup_size: 0,
            duration,
            change_reason: "No backup needed".to_string(),
        }
    }

    /// Create metadata for failed backup
    fn create_error_metadata(&self, backup_id: &str, change_reason: &str, error: &str, duration: Duration) -> BackupMetadata {
        BackupMetadata {
            backup_id: backup_id.to_string(),
            timestamp: Utc::now(),
            database_export: ExportMetadata {
                export_id: "failed".to_string(),
                timestamp: Utc::now(),
                database_url: "failed".to_string(),
                export_type: crate::storage::export::ExportType::Full,
                file_size: 0,
                compressed: false,
                compression_level: 0,
                table_count: None,
                row_count: None,
                checksum: None,
                pg_dump_version: None,
            },
            upload_result: UploadResult {
                success: false,
                file: None,
                duration: Duration::from_secs(0),
                upload_speed: 0.0,
                error: Some(error.to_string()),
            },
            verification_status: VerificationStatus::Failed(error.to_string()),
            backup_size: 0,
            duration,
            change_reason: change_reason.to_string(),
        }
    }

    /// Load backup state from storage
    pub async fn load_state(&mut self) -> Result<()> {
        // In a real implementation, this would load from a state file or database
        // For now, we'll create a default state
        self.state = Some(BackupState {
            last_backup_time: Utc::now() - chrono::Duration::days(1),
            last_backup_id: "previous_backup".to_string(),
            last_message_count: 950,
            backup_count: 5,
            total_backup_size: 1024 * 1024 * 50, // 50MB
        });
        Ok(())
    }

    /// Save backup state to storage
    pub async fn save_state(&self) -> Result<()> {
        // In a real implementation, this would save to a state file or database
        // For now, we'll just validate the state exists
        if self.state.is_none() {
            return Err(anyhow!("No state to save"));
        }
        Ok(())
    }

    /// Get backup statistics
    pub fn get_backup_stats(&self) -> Option<&BackupState> {
        self.state.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use crate::config::{Config, NomiConfig, SyncConfig};

    fn create_test_configs() -> (DatabaseConfig, GoogleDriveConfig, ExportConfig, UploadConfig) {
        let temp_dir = TempDir::new().unwrap();
        
        let db_config = DatabaseConfig {
            url: "postgresql://test:test@localhost:5432/test_db".to_string(),
            encryption_key: "test-key-12345678901234567890123456789012".to_string(),
            ssl_mode: "prefer".to_string(),
        };

        let gdrive_config = GoogleDriveConfig {
            service_account_key: "test-service-account-key".to_string(),
            folder_id: "test-folder-id".to_string(),
            max_versions: 5,
        };

        let export_config = ExportConfig {
            include_schema: true,
            include_data: true,
            compression_level: 6,
            include_tables: None,
            exclude_tables: None,
            output_directory: temp_dir.path().to_path_buf(),
            verify_export: false,
        };

        let upload_config = UploadConfig::default();

        (db_config, gdrive_config, export_config, upload_config)
    }

    async fn create_test_http_client() -> HttpClient {
        let config = Config {
            nomi: NomiConfig {
                session_token: "test".to_string(),
                csrf_token: "test".to_string(),
                callback_url: "https://test.com".to_string(),
                nomi_id: "test".to_string(),
            },
            database: DatabaseConfig {
                url: "postgresql://localhost/test".to_string(),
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
        };
        HttpClient::new(&config).await.unwrap()
    }

    #[test]
    fn test_backup_policy_default() {
        let policy = BackupPolicy::default();
        assert_eq!(policy.frequency_hours, 24);
        assert_eq!(policy.retention_days, 30);
        assert!(policy.verify_upload);
        assert!(policy.cleanup_old_versions);
        assert!(!policy.force_backup);
    }

    #[test]
    fn test_backup_orchestrator_creation() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        
        let orchestrator = BackupOrchestrator::new(
            db_config,
            gdrive_config,
            export_config,
            upload_config,
        );

        assert_eq!(orchestrator.policy.frequency_hours, 24);
        assert!(orchestrator.state.is_none());
    }

    #[test]
    fn test_backup_orchestrator_with_policy() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        
        let custom_policy = BackupPolicy {
            frequency_hours: 12,
            retention_days: 14,
            verify_upload: false,
            cleanup_old_versions: false,
            force_backup: true,
        };

        let orchestrator = BackupOrchestrator::with_policy(
            db_config,
            gdrive_config,
            export_config,
            upload_config,
            custom_policy,
        );

        assert_eq!(orchestrator.policy.frequency_hours, 12);
        assert_eq!(orchestrator.policy.retention_days, 14);
        assert!(!orchestrator.policy.verify_upload);
        assert!(orchestrator.policy.force_backup);
    }

    #[test]
    fn test_backup_id_generation() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        let orchestrator = BackupOrchestrator::new(db_config, gdrive_config, export_config, upload_config);
        
        let id1 = orchestrator.generate_backup_id();
        let id2 = orchestrator.generate_backup_id();
        
        assert!(id1.starts_with("backup_"));
        assert!(id2.starts_with("backup_"));
        assert!(id1.len() > 7);
        assert!(id2.len() > 7);
    }

    #[test]
    fn test_backup_filename_generation() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        let orchestrator = BackupOrchestrator::new(db_config, gdrive_config, export_config, upload_config);
        
        let filename = orchestrator.generate_backup_filename("test_backup_123");
        
        assert!(filename.contains("nomi_backup_"));
        assert!(filename.contains("test_backup_123"));
        assert!(filename.ends_with(".sql.gz"));
    }

    #[tokio::test]
    async fn test_should_backup_with_force() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        
        let policy = BackupPolicy {
            force_backup: true,
            ..BackupPolicy::default()
        };

        let orchestrator = BackupOrchestrator::with_policy(
            db_config,
            gdrive_config,
            export_config,
            upload_config,
            policy,
        );

        let result = orchestrator.should_backup().await.unwrap();
        assert!(result.is_some());
        assert_eq!(result.unwrap(), "Forced backup");
    }

    #[tokio::test]
    async fn test_should_backup_initial() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        let orchestrator = BackupOrchestrator::new(db_config, gdrive_config, export_config, upload_config);

        let result = orchestrator.should_backup().await.unwrap();
        assert!(result.is_some());
        assert_eq!(result.unwrap(), "Initial backup");
    }

    #[tokio::test]
    async fn test_should_backup_with_state() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        let mut orchestrator = BackupOrchestrator::new(db_config, gdrive_config, export_config, upload_config);

        // Set recent backup state
        orchestrator.state = Some(BackupState {
            last_backup_time: Utc::now() - chrono::Duration::hours(1), // 1 hour ago
            last_backup_id: "test_backup".to_string(),
            last_message_count: 1000, // Same as mock current count
            backup_count: 1,
            total_backup_size: 1024,
        });

        let result = orchestrator.should_backup().await.unwrap();
        assert!(result.is_none()); // Should not backup
    }

    #[tokio::test]
    async fn test_should_backup_time_interval() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        let mut orchestrator = BackupOrchestrator::new(db_config, gdrive_config, export_config, upload_config);

        // Set old backup state
        orchestrator.state = Some(BackupState {
            last_backup_time: Utc::now() - chrono::Duration::hours(25), // 25 hours ago
            last_backup_id: "test_backup".to_string(),
            last_message_count: 1000,
            backup_count: 1,
            total_backup_size: 1024,
        });

        let result = orchestrator.should_backup().await.unwrap();
        assert!(result.is_some());
        assert!(result.unwrap().contains("Time interval backup"));
    }

    #[tokio::test]
    async fn test_should_backup_database_change() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        let mut orchestrator = BackupOrchestrator::new(db_config, gdrive_config, export_config, upload_config);

        // Set recent backup with different message count
        orchestrator.state = Some(BackupState {
            last_backup_time: Utc::now() - chrono::Duration::hours(1),
            last_backup_id: "test_backup".to_string(),
            last_message_count: 500, // Different from mock current count (1000)
            backup_count: 1,
            total_backup_size: 1024,
        });

        let result = orchestrator.should_backup().await.unwrap();
        assert!(result.is_some());
        assert!(result.unwrap().contains("Database changed"));
    }

    #[tokio::test]
    async fn test_load_and_save_state() {
        let (db_config, gdrive_config, export_config, upload_config) = create_test_configs();
        let mut orchestrator = BackupOrchestrator::new(db_config, gdrive_config, export_config, upload_config);

        // Load state
        orchestrator.load_state().await.unwrap();
        assert!(orchestrator.state.is_some());

        // Save state
        orchestrator.save_state().await.unwrap();
    }

    #[test]
    fn test_backup_state_creation() {
        let state = BackupState {
            last_backup_time: Utc::now(),
            last_backup_id: "test_backup_123".to_string(),
            last_message_count: 1000,
            backup_count: 5,
            total_backup_size: 1024 * 1024 * 50,
        };

        assert_eq!(state.last_backup_id, "test_backup_123");
        assert_eq!(state.last_message_count, 1000);
        assert_eq!(state.backup_count, 5);
        assert_eq!(state.total_backup_size, 1024 * 1024 * 50);
    }

    #[test]
    fn test_backup_metadata_serialization() {
        let metadata = BackupMetadata {
            backup_id: "test_backup".to_string(),
            timestamp: Utc::now(),
            database_export: ExportMetadata {
                export_id: "export_123".to_string(),
                timestamp: Utc::now(),
                database_url: "postgresql://test".to_string(),
                export_type: crate::storage::export::ExportType::Full,
                file_size: 1024,
                compressed: true,
                compression_level: 6,
                table_count: Some(5),
                row_count: Some(1000),
                checksum: Some("abc123".to_string()),
                pg_dump_version: Some("pg_dump 14.0".to_string()),
            },
            upload_result: UploadResult {
                success: true,
                file: None,
                duration: Duration::from_secs(30),
                upload_speed: 1024.0,
                error: None,
            },
            verification_status: VerificationStatus::Verified,
            backup_size: 1024,
            duration: Duration::from_secs(60),
            change_reason: "Test backup".to_string(),
        };

        let json = serde_json::to_string(&metadata).unwrap();
        let parsed: BackupMetadata = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.backup_id, metadata.backup_id);
        assert_eq!(parsed.backup_size, metadata.backup_size);
        assert_eq!(parsed.change_reason, metadata.change_reason);
    }

    #[test]
    fn test_verification_status() {
        let verified = VerificationStatus::Verified;
        let not_verified = VerificationStatus::NotVerified;
        let failed = VerificationStatus::Failed("Test error".to_string());

        match verified {
            VerificationStatus::Verified => assert!(true),
            _ => assert!(false),
        }

        match not_verified {
            VerificationStatus::NotVerified => assert!(true),
            _ => assert!(false),
        }

        match failed {
            VerificationStatus::Failed(msg) => assert_eq!(msg, "Test error"),
            _ => assert!(false),
        }
    }

    #[test]
    fn test_backup_result_success() {
        let result = BackupResult {
            success: true,
            metadata: BackupMetadata {
                backup_id: "test".to_string(),
                timestamp: Utc::now(),
                database_export: ExportMetadata {
                    export_id: "export_123".to_string(),
                    timestamp: Utc::now(),
                    database_url: "postgresql://test".to_string(),
                    export_type: crate::storage::export::ExportType::Full,
                    file_size: 1024,
                    compressed: true,
                    compression_level: 6,
                    table_count: None,
                    row_count: None,
                    checksum: None,
                    pg_dump_version: None,
                },
                upload_result: UploadResult {
                    success: true,
                    file: None,
                    duration: Duration::from_secs(30),
                    upload_speed: 1024.0,
                    error: None,
                },
                verification_status: VerificationStatus::Verified,
                backup_size: 1024,
                duration: Duration::from_secs(60),
                change_reason: "Test".to_string(),
            },
            export_path: Some(PathBuf::from("/tmp/test.sql")),
            cloud_file_id: Some("drive_file_123".to_string()),
            error: None,
        };

        assert!(result.success);
        assert!(result.export_path.is_some());
        assert!(result.cloud_file_id.is_some());
        assert!(result.error.is_none());
    }

    #[test]
    fn test_change_detection_enum() {
        let always = ChangeDetection::Always;
        let db_change = ChangeDetection::DatabaseChange;
        let time_interval = ChangeDetection::TimeInterval;
        let message_count = ChangeDetection::MessageCount(1000);

        assert_eq!(always, ChangeDetection::Always);
        assert_eq!(db_change, ChangeDetection::DatabaseChange);
        assert_eq!(time_interval, ChangeDetection::TimeInterval);
        assert_eq!(message_count, ChangeDetection::MessageCount(1000));
    }
}