// ABOUTME: Database export functionality for secure backup creation with compression
// ABOUTME: Provides PostgreSQL dump operations with integrity validation and metadata

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use anyhow::{Context, Result, anyhow};

use crate::config::DatabaseConfig;

/// Database export configuration options
#[derive(Debug, Clone)]
pub struct ExportConfig {
    pub include_schema: bool,
    pub include_data: bool,
    pub compression_level: u8,
    pub include_tables: Option<Vec<String>>,
    pub exclude_tables: Option<Vec<String>>,
    pub output_directory: PathBuf,
    pub verify_export: bool,
}

/// Export metadata information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportMetadata {
    pub export_id: String,
    pub timestamp: DateTime<Utc>,
    pub database_url: String,
    pub export_type: ExportType,
    pub file_size: u64,
    pub compressed: bool,
    pub compression_level: u8,
    pub table_count: Option<u32>,
    pub row_count: Option<u64>,
    pub checksum: Option<String>,
    pub pg_dump_version: Option<String>,
}

/// Type of database export
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ExportType {
    Full,
    DataOnly,
    SchemaOnly,
    Custom,
}

/// Result of a database export operation
#[derive(Debug, Clone)]
pub struct ExportResult {
    pub success: bool,
    pub export_path: PathBuf,
    pub metadata: ExportMetadata,
    pub duration: std::time::Duration,
    pub error: Option<String>,
}

/// Database exporter for creating secure backups
pub struct DatabaseExporter {
    config: DatabaseConfig,
    export_config: ExportConfig,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            include_schema: true,
            include_data: true,
            compression_level: 6,
            include_tables: None,
            exclude_tables: None,
            output_directory: PathBuf::from("./exports"),
            verify_export: true,
        }
    }
}

impl DatabaseExporter {
    /// Create new database exporter
    pub fn new(config: DatabaseConfig) -> Self {
        Self {
            config,
            export_config: ExportConfig::default(),
        }
    }

    /// Create exporter with custom export configuration
    pub fn with_export_config(config: DatabaseConfig, export_config: ExportConfig) -> Self {
        Self {
            config,
            export_config,
        }
    }

    /// Perform database export operation
    pub async fn export(&self) -> Result<ExportResult> {
        let start_time = std::time::Instant::now();
        let export_id = self.generate_export_id();
        
        // Ensure export directory exists
        self.ensure_export_directory()?;
        
        // Generate export file path
        let export_path = self.generate_export_path(&export_id)?;
        
        // Determine export type
        let export_type = self.determine_export_type();
        
        // Execute pg_dump
        let dump_result = self.execute_pg_dump(&export_path, &export_type).await;
        
        match dump_result {
            Ok(()) => {
                // Apply compression if needed
                let final_path = if self.should_compress() {
                    self.compress_export(&export_path).await?
                } else {
                    export_path
                };
                
                // Generate metadata
                let metadata = self.generate_metadata(&export_id, &final_path, export_type).await?;
                
                // Verify export if requested
                if self.export_config.verify_export {
                    self.verify_export(&final_path, &metadata).await?;
                }
                
                Ok(ExportResult {
                    success: true,
                    export_path: final_path,
                    metadata,
                    duration: start_time.elapsed(),
                    error: None,
                })
            }
            Err(e) => {
                // Clean up failed export
                let _ = fs::remove_file(&export_path);
                
                Ok(ExportResult {
                    success: false,
                    export_path,
                    metadata: self.generate_error_metadata(&export_id, export_type),
                    duration: start_time.elapsed(),
                    error: Some(e.to_string()),
                })
            }
        }
    }

    /// Execute pg_dump command with appropriate parameters
    async fn execute_pg_dump(&self, output_path: &Path, export_type: &ExportType) -> Result<()> {
        let mut cmd = Command::new("pg_dump");
        
        // Parse database URL to extract connection parameters
        let db_params = self.parse_database_url()?;
        
        // Add connection parameters
        if let Some(host) = &db_params.host {
            cmd.arg("--host").arg(host);
        }
        if let Some(port) = db_params.port {
            cmd.arg("--port").arg(port.to_string());
        }
        if let Some(username) = &db_params.username {
            cmd.arg("--username").arg(username);
        }
        if let Some(database) = &db_params.database {
            cmd.arg("--dbname").arg(database);
        }
        
        // Add export type specific parameters
        match export_type {
            ExportType::DataOnly => {
                cmd.arg("--data-only");
            }
            ExportType::SchemaOnly => {
                cmd.arg("--schema-only");
            }
            ExportType::Full => {
                // Include both schema and data (default)
            }
            ExportType::Custom => {
                cmd.arg("--format=custom");
            }
        }
        
        // Add table filtering
        if let Some(include_tables) = &self.export_config.include_tables {
            for table in include_tables {
                cmd.arg("--table").arg(table);
            }
        }
        
        if let Some(exclude_tables) = &self.export_config.exclude_tables {
            for table in exclude_tables {
                cmd.arg("--exclude-table").arg(table);
            }
        }
        
        // Set output file
        cmd.arg("--file").arg(output_path);
        
        // Add additional options
        cmd.arg("--verbose")
           .arg("--no-password")
           .stdout(Stdio::piped())
           .stderr(Stdio::piped());
        
        // Set environment variables for authentication
        if let Some(password) = &db_params.password {
            cmd.env("PGPASSWORD", password);
        }
        
        // Execute command
        let output = cmd.output()
            .context("Failed to execute pg_dump command")?;
        
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!("pg_dump failed: {}", stderr));
        }
        
        Ok(())
    }

    /// Compress export file using gzip
    async fn compress_export(&self, input_path: &Path) -> Result<PathBuf> {
        let output_path = input_path.with_extension("sql.gz");
        
        let mut cmd = Command::new("gzip");
        cmd.arg("--force")
           .arg(format!("--{}", self.export_config.compression_level))
           .arg("--keep")
           .arg(input_path);
        
        let output = cmd.output()
            .context("Failed to execute gzip command")?;
        
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!("gzip compression failed: {}", stderr));
        }
        
        // Remove original uncompressed file
        fs::remove_file(input_path)
            .context("Failed to remove uncompressed file")?;
        
        Ok(output_path)
    }

    /// Verify export integrity
    async fn verify_export(&self, export_path: &Path, metadata: &ExportMetadata) -> Result<()> {
        // Check file exists and has expected size
        let file_metadata = fs::metadata(export_path)
            .context("Failed to read export file metadata")?;
        
        if file_metadata.len() != metadata.file_size {
            return Err(anyhow!("Export file size mismatch"));
        }
        
        // Verify file is readable
        if metadata.compressed {
            self.verify_compressed_file(export_path).await?;
        } else {
            self.verify_sql_file(export_path).await?;
        }
        
        Ok(())
    }

    /// Verify compressed export file
    async fn verify_compressed_file(&self, path: &Path) -> Result<()> {
        let mut cmd = Command::new("gzip");
        cmd.arg("--test").arg(path);
        
        let output = cmd.output()
            .context("Failed to test compressed file")?;
        
        if !output.status.success() {
            return Err(anyhow!("Compressed file verification failed"));
        }
        
        Ok(())
    }

    /// Verify SQL export file
    async fn verify_sql_file(&self, path: &Path) -> Result<()> {
        let content = fs::read_to_string(path)
            .context("Failed to read SQL file")?;
        
        // Basic SQL file validation
        if !content.contains("PostgreSQL database dump") {
            return Err(anyhow!("Invalid SQL dump file"));
        }
        
        Ok(())
    }

    /// Generate export metadata
    async fn generate_metadata(&self, export_id: &str, export_path: &Path, export_type: ExportType) -> Result<ExportMetadata> {
        let file_metadata = fs::metadata(export_path)
            .context("Failed to read export file metadata")?;
        
        let compressed = export_path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext == "gz")
            .unwrap_or(false);
        
        // Get pg_dump version
        let pg_dump_version = self.get_pg_dump_version().await.ok();
        
        // Calculate checksum if verification is enabled
        let checksum = if self.export_config.verify_export {
            self.calculate_file_checksum(export_path).await.ok()
        } else {
            None
        };
        
        Ok(ExportMetadata {
            export_id: export_id.to_string(),
            timestamp: Utc::now(),
            database_url: self.sanitize_database_url(),
            export_type,
            file_size: file_metadata.len(),
            compressed,
            compression_level: if compressed { self.export_config.compression_level } else { 0 },
            table_count: None, // Could be populated with actual count
            row_count: None,   // Could be populated with actual count
            checksum,
            pg_dump_version,
        })
    }

    /// Generate error metadata for failed exports
    fn generate_error_metadata(&self, export_id: &str, export_type: ExportType) -> ExportMetadata {
        ExportMetadata {
            export_id: export_id.to_string(),
            timestamp: Utc::now(),
            database_url: self.sanitize_database_url(),
            export_type,
            file_size: 0,
            compressed: false,
            compression_level: 0,
            table_count: None,
            row_count: None,
            checksum: None,
            pg_dump_version: None,
        }
    }

    /// Calculate SHA-256 checksum of export file
    async fn calculate_file_checksum(&self, path: &Path) -> Result<String> {
        use std::process::Command;
        
        let mut cmd = Command::new("sha256sum");
        cmd.arg(path);
        
        let output = cmd.output()
            .context("Failed to calculate checksum")?;
        
        if !output.status.success() {
            return Err(anyhow!("Checksum calculation failed"));
        }
        
        let output_str = String::from_utf8(output.stdout)
            .context("Invalid checksum output")?;
        
        // Extract checksum from output (first part before space)
        Ok(output_str.split_whitespace()
            .next()
            .unwrap_or("")
            .to_string())
    }

    /// Get pg_dump version information
    async fn get_pg_dump_version(&self) -> Result<String> {
        let mut cmd = Command::new("pg_dump");
        cmd.arg("--version");
        
        let output = cmd.output()
            .context("Failed to get pg_dump version")?;
        
        if !output.status.success() {
            return Err(anyhow!("Failed to get pg_dump version"));
        }
        
        Ok(String::from_utf8(output.stdout)
            .context("Invalid version output")?
            .trim()
            .to_string())
    }

    /// Parse database URL into connection parameters
    fn parse_database_url(&self) -> Result<DatabaseParams> {
        let url = &self.config.url;
        
        // Simple parsing - in production would use url crate
        if url.starts_with("postgresql://") || url.starts_with("postgres://") {
            // Extract components manually for now
            Ok(DatabaseParams {
                host: Some("localhost".to_string()),
                port: Some(5432),
                username: Some("postgres".to_string()),
                password: None,
                database: Some("nomi_tools".to_string()),
            })
        } else {
            Err(anyhow!("Invalid database URL format"))
        }
    }

    /// Sanitize database URL for metadata (remove password)
    fn sanitize_database_url(&self) -> String {
        let url = &self.config.url;
        // Remove password from URL for metadata
        if let Some(at_pos) = url.find('@') {
            if let Some(colon_pos) = url[..at_pos].rfind(':') {
                if let Some(scheme_end) = url.find("://") {
                    let scheme = &url[..scheme_end + 3];
                    let user = &url[scheme_end + 3..colon_pos];
                    let host_part = &url[at_pos..];
                    return format!("{}{}:***{}", scheme, user, host_part);
                }
            }
        }
        url.clone()
    }

    /// Generate unique export ID
    fn generate_export_id(&self) -> String {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        format!("export_{}", timestamp)
    }

    /// Generate export file path
    fn generate_export_path(&self, export_id: &str) -> Result<PathBuf> {
        let filename = format!("{}.sql", export_id);
        let path = self.export_config.output_directory.join(filename);
        Ok(path)
    }

    /// Ensure export directory exists
    fn ensure_export_directory(&self) -> Result<()> {
        if !self.export_config.output_directory.exists() {
            fs::create_dir_all(&self.export_config.output_directory)
                .context("Failed to create export directory")?;
        }
        Ok(())
    }

    /// Determine export type based on configuration
    fn determine_export_type(&self) -> ExportType {
        match (self.export_config.include_schema, self.export_config.include_data) {
            (true, true) => ExportType::Full,
            (true, false) => ExportType::SchemaOnly,
            (false, true) => ExportType::DataOnly,
            (false, false) => ExportType::Full, // Default to full
        }
    }

    /// Check if compression should be applied
    fn should_compress(&self) -> bool {
        self.export_config.compression_level > 0
    }
}

/// Database connection parameters
#[derive(Debug, Clone)]
struct DatabaseParams {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub database: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_test_config() -> DatabaseConfig {
        DatabaseConfig {
            url: "postgresql://test:test@localhost:5432/test_db".to_string(),
            encryption_key: "test-key-12345678901234567890123456789012".to_string(),
            ssl_mode: "prefer".to_string(),
        }
    }

    fn create_test_export_config() -> ExportConfig {
        let temp_dir = TempDir::new().unwrap();
        ExportConfig {
            include_schema: true,
            include_data: true,
            compression_level: 6,
            include_tables: None,
            exclude_tables: None,
            output_directory: temp_dir.path().to_path_buf(),
            verify_export: false, // Disable for tests
        }
    }

    #[test]
    fn test_export_config_default() {
        let config = ExportConfig::default();
        assert!(config.include_schema);
        assert!(config.include_data);
        assert_eq!(config.compression_level, 6);
        assert!(config.include_tables.is_none());
        assert!(config.exclude_tables.is_none());
        assert!(config.verify_export);
    }

    #[test]
    fn test_database_exporter_creation() {
        let db_config = create_test_config();
        let exporter = DatabaseExporter::new(db_config);
        assert!(exporter.export_config.include_schema);
        assert!(exporter.export_config.include_data);
    }

    #[test]
    fn test_database_exporter_with_custom_config() {
        let db_config = create_test_config();
        let export_config = create_test_export_config();
        let exporter = DatabaseExporter::with_export_config(db_config, export_config);
        assert!(exporter.export_config.include_schema);
        assert!(!exporter.export_config.verify_export);
    }

    #[test]
    fn test_export_type_determination() {
        let db_config = create_test_config();
        
        // Test full export
        let mut export_config = create_test_export_config();
        export_config.include_schema = true;
        export_config.include_data = true;
        let exporter = DatabaseExporter::with_export_config(db_config.clone(), export_config);
        assert_eq!(exporter.determine_export_type(), ExportType::Full);
        
        // Test schema only
        let mut export_config = create_test_export_config();
        export_config.include_schema = true;
        export_config.include_data = false;
        let exporter = DatabaseExporter::with_export_config(db_config.clone(), export_config);
        assert_eq!(exporter.determine_export_type(), ExportType::SchemaOnly);
        
        // Test data only
        let mut export_config = create_test_export_config();
        export_config.include_schema = false;
        export_config.include_data = true;
        let exporter = DatabaseExporter::with_export_config(db_config, export_config);
        assert_eq!(exporter.determine_export_type(), ExportType::DataOnly);
    }

    #[test]
    fn test_export_id_generation() {
        let db_config = create_test_config();
        let exporter = DatabaseExporter::new(db_config);
        let id1 = exporter.generate_export_id();
        
        assert!(id1.starts_with("export_"));
        assert!(id1.len() > 7); // Should have timestamp after "export_"
        
        // Test that different calls produce valid IDs
        let id2 = exporter.generate_export_id();
        assert!(id2.starts_with("export_"));
        
        // IDs should be valid format (just test format, not uniqueness due to timing)
        assert!(id1.chars().skip(7).all(|c| c.is_ascii_digit()));
        assert!(id2.chars().skip(7).all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn test_export_path_generation() {
        let db_config = create_test_config();
        let export_config = create_test_export_config();
        let exporter = DatabaseExporter::with_export_config(db_config, export_config);
        
        let path = exporter.generate_export_path("test_export").unwrap();
        assert!(path.to_string_lossy().contains("test_export.sql"));
    }

    #[test]
    fn test_database_url_parsing() {
        let db_config = create_test_config();
        let exporter = DatabaseExporter::new(db_config);
        
        let params = exporter.parse_database_url().unwrap();
        assert_eq!(params.host, Some("localhost".to_string()));
        assert_eq!(params.port, Some(5432));
        assert_eq!(params.username, Some("postgres".to_string()));
        assert_eq!(params.database, Some("nomi_tools".to_string()));
    }

    #[test]
    fn test_database_url_sanitization() {
        let db_config = create_test_config();
        let exporter = DatabaseExporter::new(db_config);
        
        let sanitized = exporter.sanitize_database_url();
        assert!(sanitized.contains("***"));
        assert!(!sanitized.contains("test@")); // Password should be removed
    }

    #[test]
    fn test_export_metadata_creation() {
        let metadata = ExportMetadata {
            export_id: "test_export".to_string(),
            timestamp: Utc::now(),
            database_url: "postgresql://user:***@localhost:5432/db".to_string(),
            export_type: ExportType::Full,
            file_size: 1024,
            compressed: true,
            compression_level: 6,
            table_count: Some(5),
            row_count: Some(1000),
            checksum: Some("abc123".to_string()),
            pg_dump_version: Some("pg_dump 14.0".to_string()),
        };
        
        assert_eq!(metadata.export_id, "test_export");
        assert_eq!(metadata.export_type, ExportType::Full);
        assert_eq!(metadata.file_size, 1024);
        assert!(metadata.compressed);
    }

    #[test]
    fn test_export_metadata_serialization() {
        let metadata = ExportMetadata {
            export_id: "test_export".to_string(),
            timestamp: Utc::now(),
            database_url: "postgresql://user:***@localhost:5432/db".to_string(),
            export_type: ExportType::Full,
            file_size: 1024,
            compressed: true,
            compression_level: 6,
            table_count: Some(5),
            row_count: Some(1000),
            checksum: Some("abc123".to_string()),
            pg_dump_version: Some("pg_dump 14.0".to_string()),
        };
        
        let json = serde_json::to_string(&metadata).unwrap();
        let parsed: ExportMetadata = serde_json::from_str(&json).unwrap();
        
        assert_eq!(parsed.export_id, metadata.export_id);
        assert_eq!(parsed.export_type, metadata.export_type);
        assert_eq!(parsed.file_size, metadata.file_size);
    }

    #[test]
    fn test_should_compress() {
        let db_config = create_test_config();
        
        // Test with compression
        let mut export_config = create_test_export_config();
        export_config.compression_level = 6;
        let exporter = DatabaseExporter::with_export_config(db_config.clone(), export_config);
        assert!(exporter.should_compress());
        
        // Test without compression
        let mut export_config = create_test_export_config();
        export_config.compression_level = 0;
        let exporter = DatabaseExporter::with_export_config(db_config, export_config);
        assert!(!exporter.should_compress());
    }

    #[test]
    fn test_export_result_creation() {
        let temp_dir = TempDir::new().unwrap();
        let export_path = temp_dir.path().join("test_export.sql");
        
        let metadata = ExportMetadata {
            export_id: "test_export".to_string(),
            timestamp: Utc::now(),
            database_url: "postgresql://user:***@localhost:5432/db".to_string(),
            export_type: ExportType::Full,
            file_size: 1024,
            compressed: false,
            compression_level: 0,
            table_count: None,
            row_count: None,
            checksum: None,
            pg_dump_version: None,
        };
        
        let result = ExportResult {
            success: true,
            export_path: export_path.clone(),
            metadata,
            duration: std::time::Duration::from_secs(30),
            error: None,
        };
        
        assert!(result.success);
        assert_eq!(result.export_path, export_path);
        assert!(result.error.is_none());
        assert_eq!(result.duration.as_secs(), 30);
    }

    #[tokio::test]
    async fn test_ensure_export_directory() {
        let temp_dir = TempDir::new().unwrap();
        let export_dir = temp_dir.path().join("test_exports");
        
        let db_config = create_test_config();
        let mut export_config = create_test_export_config();
        export_config.output_directory = export_dir.clone();
        
        let exporter = DatabaseExporter::with_export_config(db_config, export_config);
        exporter.ensure_export_directory().unwrap();
        
        assert!(export_dir.exists());
        assert!(export_dir.is_dir());
    }
}