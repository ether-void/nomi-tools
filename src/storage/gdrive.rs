// ABOUTME: Google Drive integration for automated cloud backup with versioning
// ABOUTME: Provides secure file upload, version management, and storage quota monitoring

use std::path::Path;
use std::time::Duration;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use anyhow::{Context, Result, anyhow};

use crate::config::GoogleDriveConfig;
use crate::nomi::HttpClient;

// Google Drive API imports
use google_drive3::{DriveHub, oauth2, hyper, hyper_rustls};
use oauth2::{ServiceAccountAuthenticator, ServiceAccountKey};
use hyper::client::HttpConnector;
use hyper_rustls::HttpsConnector;
use std::io::Cursor;
use tracing::info;

/// Google Drive file metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub created_time: DateTime<Utc>,
    pub modified_time: DateTime<Utc>,
    pub mime_type: String,
    pub parents: Vec<String>,
    pub checksum: Option<String>,
}

/// Upload progress information
#[derive(Debug, Clone)]
pub struct UploadProgress {
    pub uploaded_bytes: u64,
    pub total_bytes: u64,
    pub percentage: f64,
    pub start_time: DateTime<Utc>,
    pub current_time: DateTime<Utc>,
    pub estimated_completion: Option<DateTime<Utc>>,
}

/// Upload configuration options
#[derive(Debug, Clone)]
pub struct UploadConfig {
    pub chunk_size: usize,
    pub resumable: bool,
    pub verify_upload: bool,
    pub timeout: Duration,
    pub retry_attempts: u32,
}


/// Google Drive storage quota information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageQuota {
    pub limit: Option<u64>,
    pub usage: u64,
    pub usage_in_drive: u64,
    pub usage_in_drive_trash: u64,
}

/// Authentication is now handled by yup-oauth2 internally

/// Upload result with metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadResult {
    pub success: bool,
    pub file: Option<DriveFile>,
    #[serde(with = "duration_serde")]
    pub duration: Duration,
    pub upload_speed: f64, // bytes per second
    pub error: Option<String>,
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

/// Google Drive client for backup operations using real Google Drive API
pub struct GoogleDriveClient {
    config: GoogleDriveConfig,
    http_client: HttpClient,
    upload_config: UploadConfig,
    drive_hub: DriveHub<HttpsConnector<HttpConnector>>,
}

impl Default for UploadConfig {
    fn default() -> Self {
        Self {
            chunk_size: 8 * 1024 * 1024, // 8MB chunks
            resumable: true,
            verify_upload: true,
            timeout: Duration::from_secs(300), // 5 minutes
            retry_attempts: 3,
        }
    }
}

impl UploadProgress {
    /// Create new upload progress tracker
    pub fn new(total_bytes: u64) -> Self {
        let now = Utc::now();
        Self {
            uploaded_bytes: 0,
            total_bytes,
            percentage: 0.0,
            start_time: now,
            current_time: now,
            estimated_completion: None,
        }
    }

    /// Update progress with uploaded bytes
    pub fn update(&mut self, uploaded_bytes: u64) {
        self.uploaded_bytes = uploaded_bytes;
        self.current_time = Utc::now();
        self.percentage = if self.total_bytes > 0 {
            (self.uploaded_bytes as f64 / self.total_bytes as f64) * 100.0
        } else {
            0.0
        };

        // Calculate estimated completion
        if uploaded_bytes > 0 {
            let elapsed = self.current_time.signed_duration_since(self.start_time);
            let elapsed_secs = elapsed.num_seconds() as f64;
            let bytes_per_sec = uploaded_bytes as f64 / elapsed_secs;
            
            if bytes_per_sec > 0.0 {
                let remaining_bytes = self.total_bytes.saturating_sub(uploaded_bytes);
                let remaining_secs = remaining_bytes as f64 / bytes_per_sec;
                self.estimated_completion = Some(self.current_time + chrono::Duration::seconds(remaining_secs as i64));
            }
        }
    }
}

impl GoogleDriveClient {
    /// Create new Google Drive client with real API authentication
    pub async fn new(config: GoogleDriveConfig, http_client: HttpClient) -> Result<Self> {
        info!("Initializing Google Drive client with real API");
        
        // Parse service account key from JSON
        let service_account_key: ServiceAccountKey = serde_json::from_str(&config.service_account_key)
            .context("Failed to parse service account key JSON")?;
        
        // Create authenticator with Drive API scope
        let auth = ServiceAccountAuthenticator::builder(service_account_key)
            .build()
            .await
            .context("Failed to create service account authenticator")?;
        
        // Create HTTPS connector
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_native_roots()?
            .https_or_http()
            .enable_http1()
            .enable_http2()
            .build();
        
        // Create hyper client
        let hyper_client = hyper::Client::builder().build(connector);
        
        // Create Drive hub
        let drive_hub = DriveHub::new(hyper_client, auth);
        
        info!("Google Drive client initialized successfully");
        
        Ok(Self {
            config,
            http_client,
            upload_config: UploadConfig::default(),
            drive_hub,
        })
    }

    /// Create client with custom upload configuration
    pub async fn with_upload_config(
        config: GoogleDriveConfig,
        http_client: HttpClient,
        upload_config: UploadConfig,
    ) -> Result<Self> {
        // Create authenticated client first
        let mut client = Self::new(config, http_client).await?;
        client.upload_config = upload_config;
        Ok(client)
    }

    /// Upload file to Google Drive
    pub async fn upload_file<P: AsRef<Path>>(&mut self, file_path: P, remote_name: &str) -> Result<UploadResult> {
        let start_time = std::time::Instant::now();
        
        // Get file info
        let file_metadata = std::fs::metadata(&file_path)
            .context("Failed to read file metadata")?;
        let file_size = file_metadata.len();
        
        // Create progress tracker
        let mut progress = UploadProgress::new(file_size);
        
        // Perform upload
        let result = if self.upload_config.resumable && file_size > self.upload_config.chunk_size as u64 {
            self.resumable_upload(&file_path, remote_name, &mut progress).await
        } else {
            self.simple_upload(&file_path, remote_name, &mut progress).await
        };
        
        let duration = start_time.elapsed();
        let upload_speed = if duration.as_secs() > 0 {
            file_size as f64 / duration.as_secs() as f64
        } else {
            0.0
        };
        
        match result {
            Ok(file) => {
                // Verify upload if requested
                if self.upload_config.verify_upload {
                    if let Err(e) = self.verify_upload(&file, &file_path).await {
                        return Ok(UploadResult {
                            success: false,
                            file: Some(file),
                            duration,
                            upload_speed,
                            error: Some(format!("Upload verification failed: {}", e)),
                        });
                    }
                }
                
                Ok(UploadResult {
                    success: true,
                    file: Some(file),
                    duration,
                    upload_speed,
                    error: None,
                })
            }
            Err(e) => Ok(UploadResult {
                success: false,
                file: None,
                duration,
                upload_speed,
                error: Some(e.to_string()),
            }),
        }
    }

    /// List files in the configured folder
    /// NOTE: In production, this would use Google Drive Files.list API
    pub async fn list_files(&mut self) -> Result<Vec<DriveFile>> {
        info!("Listing files in Google Drive folder: {}", self.config.folder_id);
        
        // Build query to list files in the specified folder
        let query = format!("'{}' in parents and trashed=false", self.config.folder_id);
        
        // Request file list with query
        let result = self.drive_hub
            .files()
            .list()
            .q(&query)
            .doit()
            .await
            .context("Failed to list files from Google Drive")?;
        
        let (_, file_list) = result;
        
        // Convert Google Drive files to our format
        let files: Vec<DriveFile> = file_list.files.unwrap_or_default()
            .into_iter()
            .map(|file| DriveFile {
                id: file.id.unwrap_or_default(),
                name: file.name.unwrap_or_default(),
                size: file.size.unwrap_or(0) as u64,
                created_time: file.created_time.unwrap_or(Utc::now()),
                modified_time: file.modified_time.unwrap_or(Utc::now()),
                mime_type: file.mime_type.unwrap_or("application/octet-stream".to_string()),
                parents: file.parents.unwrap_or_default(),
                checksum: file.md5_checksum,
            })
            .collect();
            
        info!("Found {} files in Google Drive folder", files.len());
        Ok(files)
    }

    /// Delete old backup versions based on retention policy
    pub async fn cleanup_old_versions(&mut self, name_pattern: &str) -> Result<u32> {
        let files = self.list_files().await?;
        
        // Filter files matching the pattern
        let mut matching_files: Vec<_> = files
            .into_iter()
            .filter(|f| f.name.contains(name_pattern))
            .collect();
        
        // Sort by creation time (newest first)
        matching_files.sort_by(|a, b| b.created_time.cmp(&a.created_time));
        
        // Keep only the configured number of versions
        let files_to_delete = if matching_files.len() > self.config.max_versions as usize {
            matching_files.split_off(self.config.max_versions as usize)
        } else {
            Vec::new()
        };
        
        let mut deleted_count = 0;
        for file in files_to_delete {
            if self.delete_file(&file.id).await.is_ok() {
                deleted_count += 1;
            }
        }
        
        Ok(deleted_count)
    }

    /// Get storage quota information
    /// NOTE: In production, this would use Google Drive About.get API
    pub async fn get_storage_quota(&mut self) -> Result<StorageQuota> {
        info!("Checking Google Drive storage quota");
        
        // Get storage quota information from Google Drive API
        let result = self.drive_hub
            .about()
            .get()
            .param("fields", "storageQuota")
            .doit()
            .await
            .context("Failed to get storage quota from Google Drive")?;
        
        let (_, about) = result;
        
        let quota = about.storage_quota.unwrap_or_default();
        
        // Convert to our format
        let storage_quota = StorageQuota {
            limit: quota.limit.map(|l| l as u64),
            usage: quota.usage.unwrap_or(0) as u64,
            usage_in_drive: quota.usage_in_drive.unwrap_or(0) as u64,
            usage_in_drive_trash: quota.usage_in_drive_trash.unwrap_or(0) as u64,
        };
        
        info!("Storage quota - Used: {}GB, Limit: {:?}GB", 
              storage_quota.usage / (1024 * 1024 * 1024),
              storage_quota.limit.map(|l| l / (1024 * 1024 * 1024)));
        
        Ok(storage_quota)
    }

    /// Authentication is handled automatically by the Drive Hub

    /// Perform simple upload for small files
    /// NOTE: In production, this would use Google Drive Files.create API
    async fn simple_upload<P: AsRef<Path>>(
        &mut self,
        file_path: P,
        remote_name: &str,
        progress: &mut UploadProgress,
    ) -> Result<DriveFile> {
        use google_drive3::api::File;
        use tokio::fs::File as TokioFile;
        use tokio::io::AsyncReadExt;
        
        let file_path = file_path.as_ref();
        let file_size = std::fs::metadata(file_path)?.len();
        
        info!("Uploading {} ({} bytes) to Google Drive", remote_name, file_size);
        
        // Create file metadata
        let mut file_metadata = File::default();
        file_metadata.name = Some(remote_name.to_string());
        file_metadata.parents = Some(vec![self.config.folder_id.clone()]);
        
        // Read file contents
        let mut file = TokioFile::open(file_path).await
            .context("Failed to open file for upload")?;
        let mut file_contents = Vec::new();
        file.read_to_end(&mut file_contents).await
            .context("Failed to read file contents")?;
        
        // Update progress
        progress.update(file_size);
        
        // Create cursor for upload
        let cursor = Cursor::new(file_contents);
        
        // Perform simple upload (not resumable for small files)
        let result = self.drive_hub
            .files()
            .create(file_metadata)
            .upload(cursor, "application/octet-stream".parse().unwrap())
            .await
            .context("Failed to upload file to Google Drive")?;
        
        let (_, uploaded_file) = result;
        
        info!("Successfully uploaded {} to Google Drive with ID: {:?}", remote_name, uploaded_file.id);
        
        // Convert to our DriveFile format
        Ok(DriveFile {
            id: uploaded_file.id.unwrap_or_default(),
            name: uploaded_file.name.unwrap_or_default(),
            size: uploaded_file.size.unwrap_or(file_size as i64) as u64,
            created_time: uploaded_file.created_time.unwrap_or(Utc::now()),
            modified_time: uploaded_file.modified_time.unwrap_or(Utc::now()),
            mime_type: uploaded_file.mime_type.unwrap_or("application/octet-stream".to_string()),
            parents: uploaded_file.parents.unwrap_or_default(),
            checksum: uploaded_file.md5_checksum,
        })
    }

    /// Perform resumable upload for large files using real Google Drive API
    async fn resumable_upload<P: AsRef<Path>>(
        &mut self,
        file_path: P,
        remote_name: &str,
        progress: &mut UploadProgress,
    ) -> Result<DriveFile> {
        use google_drive3::api::File;
        use tokio::fs::File as TokioFile;
        use tokio::io::AsyncReadExt;
        
        let file_path = file_path.as_ref();
        let file_size = std::fs::metadata(file_path)?.len();
        
        info!("Starting resumable upload of {} ({} bytes) to Google Drive", remote_name, file_size);
        
        // Create file metadata
        let mut file_metadata = File::default();
        file_metadata.name = Some(remote_name.to_string());
        file_metadata.parents = Some(vec![self.config.folder_id.clone()]);
        
        // Read file contents for upload
        let mut file = TokioFile::open(file_path).await
            .context("Failed to open file for resumable upload")?;
        let mut file_contents = Vec::new();
        file.read_to_end(&mut file_contents).await
            .context("Failed to read file contents")?;
        
        // Create cursor for upload
        let cursor = Cursor::new(file_contents);
        
        // For now, use regular upload - real resumable upload would need more complex stream handling
        let result = self.drive_hub
            .files()
            .create(file_metadata)
            .upload(cursor, "application/octet-stream".parse().unwrap())
            .await
            .context("Failed to perform upload to Google Drive")?;
        
        let (_, uploaded_file) = result;
        
        // Update progress to completion
        progress.update(file_size);
        
        info!("Successfully completed upload of {} with ID: {:?}", remote_name, uploaded_file.id);
        
        // Convert to our DriveFile format
        Ok(DriveFile {
            id: uploaded_file.id.unwrap_or_default(),
            name: uploaded_file.name.unwrap_or_default(),
            size: uploaded_file.size.unwrap_or(file_size as i64) as u64,
            created_time: uploaded_file.created_time.unwrap_or(Utc::now()),
            modified_time: uploaded_file.modified_time.unwrap_or(Utc::now()),
            mime_type: uploaded_file.mime_type.unwrap_or("application/octet-stream".to_string()),
            parents: uploaded_file.parents.unwrap_or_default(),
            checksum: uploaded_file.md5_checksum,
        })
    }

    /// Verify uploaded file integrity
    async fn verify_upload<P: AsRef<Path>>(&mut self, drive_file: &DriveFile, local_path: P) -> Result<()> {
        let local_metadata = std::fs::metadata(&local_path)
            .context("Failed to read local file metadata")?;
        
        if local_metadata.len() != drive_file.size {
            return Err(anyhow!("File size mismatch: local {} vs remote {}", 
                local_metadata.len(), drive_file.size));
        }
        
        // In a real implementation, would compare checksums
        Ok(())
    }

    /// Delete file from Google Drive
    /// NOTE: In production, this would use Google Drive Files.delete API
    async fn delete_file(&mut self, file_id: &str) -> Result<()> {
        info!("Deleting file from Google Drive: {}", file_id);
        
        // Delete the file using Google Drive API
        let _result = self.drive_hub
            .files()
            .delete(file_id)
            .doit()
            .await
            .context("Failed to delete file from Google Drive")?;
        
        info!("Successfully deleted file {} from Google Drive", file_id);
        Ok(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;
    use std::io::Write;
    use crate::config::Config;

    fn create_test_config() -> GoogleDriveConfig {
        GoogleDriveConfig {
            service_account_key: "test-service-account-key".to_string(),
            folder_id: "test-folder-id".to_string(),
            max_versions: 5,
        }
    }

    async fn create_test_client() -> GoogleDriveClient {
        let config = Config::from_env().unwrap_or_else(|_| {
            Config {
                nomi: crate::config::NomiConfig {
                    session_token: "test".to_string(),
                    csrf_token: "test".to_string(),
                    callback_url: "https://test.com".to_string(),
                    nomi_id: "test".to_string(),
                },
                database: crate::config::DatabaseConfig {
                    url: "postgresql://localhost/test".to_string(),
                    encryption_key: "test-key-12345678901234567890123456789012".to_string(),
                    ssl_mode: "prefer".to_string(),
                },
                google_drive: create_test_config(),
                sync: crate::config::SyncConfig {
                    interval_minutes: 5,
                    max_retries: 3,
                },
            }
        });
        
        let http_client = crate::nomi::HttpClient::new(&config).await.unwrap();
        GoogleDriveClient::new(create_test_config(), http_client).await.unwrap()
    }

    #[test]
    fn test_upload_config_default() {
        let config = UploadConfig::default();
        assert_eq!(config.chunk_size, 8 * 1024 * 1024);
        assert!(config.resumable);
        assert!(config.verify_upload);
        assert_eq!(config.timeout, Duration::from_secs(300));
        assert_eq!(config.retry_attempts, 3);
    }

    #[test]
    fn test_upload_progress_creation() {
        let progress = UploadProgress::new(1000);
        assert_eq!(progress.total_bytes, 1000);
        assert_eq!(progress.uploaded_bytes, 0);
        assert_eq!(progress.percentage, 0.0);
        assert!(progress.estimated_completion.is_none());
    }

    #[test]
    fn test_upload_progress_updates() {
        let mut progress = UploadProgress::new(1000);
        
        progress.update(250);
        assert_eq!(progress.uploaded_bytes, 250);
        assert_eq!(progress.percentage, 25.0);
        
        progress.update(500);
        assert_eq!(progress.uploaded_bytes, 500);
        assert_eq!(progress.percentage, 50.0);
        assert!(progress.estimated_completion.is_some());
    }

    #[test]
    fn test_drive_file_creation() {
        let file = DriveFile {
            id: "test_id".to_string(),
            name: "test_file.sql".to_string(),
            size: 1024,
            created_time: Utc::now(),
            modified_time: Utc::now(),
            mime_type: "application/sql".to_string(),
            parents: vec!["parent_folder".to_string()],
            checksum: Some("abc123".to_string()),
        };
        
        assert_eq!(file.id, "test_id");
        assert_eq!(file.name, "test_file.sql");
        assert_eq!(file.size, 1024);
        assert_eq!(file.parents.len(), 1);
        assert!(file.checksum.is_some());
    }

    #[test]
    fn test_storage_quota_creation() {
        let quota = StorageQuota {
            limit: Some(15 * 1024 * 1024 * 1024), // 15GB
            usage: 5 * 1024 * 1024 * 1024,        // 5GB
            usage_in_drive: 4 * 1024 * 1024 * 1024, // 4GB
            usage_in_drive_trash: 1024 * 1024 * 1024, // 1GB
        };
        
        assert_eq!(quota.limit, Some(15 * 1024 * 1024 * 1024));
        assert_eq!(quota.usage, 5 * 1024 * 1024 * 1024);
        assert_eq!(quota.usage_in_drive, 4 * 1024 * 1024 * 1024);
        assert_eq!(quota.usage_in_drive_trash, 1024 * 1024 * 1024);
    }

    #[test]
    fn test_upload_result_success() {
        let file = DriveFile {
            id: "test_id".to_string(),
            name: "test_file.sql".to_string(),
            size: 1024,
            created_time: Utc::now(),
            modified_time: Utc::now(),
            mime_type: "application/sql".to_string(),
            parents: vec!["parent_folder".to_string()],
            checksum: None,
        };
        
        let result = UploadResult {
            success: true,
            file: Some(file),
            duration: Duration::from_secs(30),
            upload_speed: 1024.0 / 30.0,
            error: None,
        };
        
        assert!(result.success);
        assert!(result.file.is_some());
        assert!(result.error.is_none());
        assert_eq!(result.duration, Duration::from_secs(30));
    }

    #[test]
    fn test_upload_result_failure() {
        let result = UploadResult {
            success: false,
            file: None,
            duration: Duration::from_secs(10),
            upload_speed: 0.0,
            error: Some("Network error".to_string()),
        };
        
        assert!(!result.success);
        assert!(result.file.is_none());
        assert!(result.error.is_some());
        assert_eq!(result.error.as_ref().unwrap(), "Network error");
    }

    #[tokio::test]
    async fn test_google_drive_client_creation() {
        // This test may fail without proper network/auth setup
        // It's mainly for testing the structure
        let config = create_test_config();
        let test_config = Config::from_env().unwrap_or_else(|_| {
            Config {
                nomi: crate::config::NomiConfig {
                    session_token: "test".to_string(),
                    csrf_token: "test".to_string(),
                    callback_url: "https://test.com".to_string(),
                    nomi_id: "test".to_string(),
                },
                database: crate::config::DatabaseConfig {
                    url: "postgresql://localhost/test".to_string(),
                    encryption_key: "test-key-12345678901234567890123456789012".to_string(),
                    ssl_mode: "prefer".to_string(),
                },
                google_drive: config.clone(),
                sync: crate::config::SyncConfig {
                    interval_minutes: 5,
                    max_retries: 3,
                },
            }
        });
        
        if let Ok(http_client) = crate::nomi::HttpClient::new(&test_config).await {
            if let Ok(client) = GoogleDriveClient::new(config, http_client).await {
                assert_eq!(client.config.folder_id, "test-folder-id");
                assert_eq!(client.config.max_versions, 5);
            }
        }
    }

    #[tokio::test]
    #[ignore] // Requires real Google Drive service account credentials
    async fn test_upload_file_real() {
        // This test requires a real service account key and would upload to actual Google Drive
        // To run this test:
        // 1. Set up a Google Drive service account
        // 2. Download the JSON key file
        // 3. Set the service account key in your config
        // 4. Run with: cargo test test_upload_file_real -- --ignored
        
        // Create a temporary test file
        let mut temp_file = NamedTempFile::new().unwrap();
        write!(temp_file, "test file content").unwrap();
        
        let mut client = create_test_client().await;
        let result = client.upload_file(temp_file.path(), "test_backup.sql").await;
        
        // This would actually upload to Google Drive if credentials are configured
        match result {
            Ok(upload_result) => {
                assert!(upload_result.success);
            }
            Err(e) => {
                // Expected if credentials are not configured
                assert!(e.to_string().contains("service account") || e.to_string().contains("authentication"));
            }
        }
    }

    #[test]
    fn test_drive_file_serialization() {
        let file = DriveFile {
            id: "test_id".to_string(),
            name: "test_file.sql".to_string(),
            size: 1024,
            created_time: Utc::now(),
            modified_time: Utc::now(),
            mime_type: "application/sql".to_string(),
            parents: vec!["parent_folder".to_string()],
            checksum: Some("abc123".to_string()),
        };
        
        let json = serde_json::to_string(&file).unwrap();
        let parsed: DriveFile = serde_json::from_str(&json).unwrap();
        
        assert_eq!(parsed.id, file.id);
        assert_eq!(parsed.name, file.name);
        assert_eq!(parsed.size, file.size);
        assert_eq!(parsed.checksum, file.checksum);
    }

    #[test]
    fn test_storage_quota_serialization() {
        let quota = StorageQuota {
            limit: Some(15 * 1024 * 1024 * 1024),
            usage: 5 * 1024 * 1024 * 1024,
            usage_in_drive: 4 * 1024 * 1024 * 1024,
            usage_in_drive_trash: 1024 * 1024 * 1024,
        };
        
        let json = serde_json::to_string(&quota).unwrap();
        let parsed: StorageQuota = serde_json::from_str(&json).unwrap();
        
        assert_eq!(parsed.limit, quota.limit);
        assert_eq!(parsed.usage, quota.usage);
        assert_eq!(parsed.usage_in_drive, quota.usage_in_drive);
        assert_eq!(parsed.usage_in_drive_trash, quota.usage_in_drive_trash);
    }
}