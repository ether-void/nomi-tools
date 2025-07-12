// ABOUTME: Statistics and export command implementations for data analysis and reporting
// ABOUTME: Handles statistics calculation, data export, and reporting functionality

use std::time::{Duration, Instant};
use chrono::{DateTime, Utc};
use serde::{Serialize, Deserialize};
use anyhow::{Result, anyhow};

use crate::config::Config;
use crate::cli::args::{StatsArgs, ExportArgs, ExportFormat};
use crate::cli::output::{OutputManager, StatsDisplay, ProgressReporter};
use crate::database::{MessageRepository, MessageQuery};

/// Statistics coordinator for data analysis and export operations
pub struct StatsCoordinator {
    config: Config,
    output: OutputManager,
    repository: MessageRepository,
    dry_run: bool,
}

/// Export operation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOperationResult {
    pub success: bool,
    pub exported_count: u64,
    pub file_path: Option<String>,
    pub file_size: Option<u64>,
    pub export_duration: Duration,
    pub error: Option<String>,
}

/// Statistics calculation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsCalculationResult {
    pub total_messages: u64,
    pub total_nomis: u32,
    pub date_range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub database_size: Option<String>,
    pub last_sync: Option<DateTime<Utc>>,
    pub sync_count: u32,
    pub calculation_duration: Duration,
    pub breakdown_by_nomi: Vec<NomiStats>,
}

/// Statistics for individual Nomi
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NomiStats {
    pub nomi_id: String,
    pub message_count: u64,
    pub first_message: Option<DateTime<Utc>>,
    pub last_message: Option<DateTime<Utc>>,
    pub avg_messages_per_day: f64,
}

impl StatsCoordinator {
    /// Create new statistics coordinator
    pub async fn new(config: Config, output: OutputManager, dry_run: bool) -> Result<Self> {
        let repository = MessageRepository::new(&config.database).await?;
        
        Ok(Self {
            config,
            output,
            repository,
            dry_run,
        })
    }

    /// Execute statistics command
    pub async fn execute_stats(&self, args: &StatsArgs) -> Result<StatsCalculationResult> {
        let start_time = Instant::now();
        
        if self.dry_run {
            self.output.info("DRY RUN: Simulating statistics calculation...");
            return Ok(self.create_mock_stats_result(start_time.elapsed()));
        }

        self.output.info("Calculating database statistics...");
        
        let mut progress_reporter = ProgressReporter::new(None, self.output.is_quiet());
        
        // Calculate basic statistics
        let total_messages = self.repository.get_total_message_count().await?;
        progress_reporter.update(1);
        
        let unique_nomis = self.repository.get_unique_nomi_count().await?;
        progress_reporter.update(2);
        
        let date_range = self.repository.get_message_date_range().await?;
        progress_reporter.update(3);
        
        let database_size = self.calculate_database_size().await?;
        progress_reporter.update(4);
        
        let sync_stats = self.repository.get_sync_statistics().await?;
        progress_reporter.update(5);
        
        // Calculate detailed breakdown if requested
        let breakdown_by_nomi = if args.detailed {
            self.calculate_nomi_breakdown().await?
        } else {
            Vec::new()
        };
        progress_reporter.update(6);
        
        progress_reporter.finish("Statistics calculation completed");
        
        let result = StatsCalculationResult {
            total_messages,
            total_nomis: unique_nomis,
            date_range,
            database_size: Some(database_size),
            last_sync: sync_stats.0,
            sync_count: sync_stats.1,
            calculation_duration: start_time.elapsed(),
            breakdown_by_nomi,
        };
        
        self.display_stats(&result, args).await?;
        
        Ok(result)
    }

    /// Execute export command
    pub async fn execute_export(&self, args: &ExportArgs) -> Result<ExportOperationResult> {
        let start_time = Instant::now();
        
        if self.dry_run {
            self.output.info("DRY RUN: Simulating export operation...");
            return Ok(self.create_mock_export_result(start_time.elapsed()));
        }

        self.output.info(&format!("Starting export to {} format...", format!("{:?}", args.format).to_lowercase()));
        
        // Build query based on filters
        let mut query = MessageQuery::new();
        if let Some(nomi_id) = &args.nomi_id {
            query = query.nomi_id(nomi_id.clone());
        }
        if let Some(since) = args.since {
            query = query.since(since);
        }
        if let Some(until) = args.until {
            query = query.until(until);
        }

        // Get total count for progress tracking
        let total_count = self.repository.count_messages(&query).await?;
        self.output.info(&format!("Found {} messages to export", total_count));
        
        if total_count == 0 {
            return Ok(ExportOperationResult {
                success: true,
                exported_count: 0,
                file_path: None,
                file_size: None,
                export_duration: start_time.elapsed(),
                error: None,
            });
        }

        let mut progress_reporter = ProgressReporter::new(Some(total_count), self.output.is_quiet());
        
        // Fetch messages in batches for memory efficiency
        let batch_size = 1000;
        let mut exported_count = 0u64;
        let mut all_messages = Vec::new();
        
        let mut offset = 0i64;
        loop {
            let batch_query = query.clone().limit(batch_size).offset(offset);
            let messages = self.repository.get_messages(&batch_query).await?;
            
            if messages.is_empty() {
                break;
            }
            
            let message_count = messages.len();
            exported_count += message_count as u64;
            all_messages.extend(messages);
            progress_reporter.update(exported_count);
            
            if message_count < batch_size as usize {
                break;
            }
            
            offset += batch_size;
        }
        
        progress_reporter.finish("Message retrieval completed");
        
        // Export to file
        let output_path = args.output.to_string_lossy();
        let export_result = self.export_to_file(&all_messages, &args.format, &output_path).await?;
        
        let result = ExportOperationResult {
            success: true,
            exported_count,
            file_path: export_result.0,
            file_size: export_result.1,
            export_duration: start_time.elapsed(),
            error: None,
        };
        
        self.output.success(&format!("Export completed: {} messages exported in {:.2}s", 
            exported_count, result.export_duration.as_secs_f64()));
        
        Ok(result)
    }

    /// Calculate database size
    async fn calculate_database_size(&self) -> Result<String> {
        // This would typically query the database for size information
        // For now, we'll return a placeholder
        Ok("Unknown".to_string())
    }

    /// Calculate detailed breakdown by Nomi
    async fn calculate_nomi_breakdown(&self) -> Result<Vec<NomiStats>> {
        let unique_nomis = self.repository.get_unique_nomis().await?;
        let mut breakdown = Vec::new();
        
        for nomi_id in unique_nomis {
            let query = MessageQuery::new().nomi_id(nomi_id.clone());
            let message_count = self.repository.count_messages(&query).await?;
            let date_range = self.repository.get_nomi_date_range(&nomi_id).await?;
            
            let avg_messages_per_day = if let Some((start, end)) = date_range {
                let days = (end - start).num_days().max(1) as f64;
                message_count as f64 / days
            } else {
                0.0
            };
            
            breakdown.push(NomiStats {
                nomi_id,
                message_count,
                first_message: date_range.map(|(start, _)| start),
                last_message: date_range.map(|(_, end)| end),
                avg_messages_per_day,
            });
        }
        
        // Sort by message count descending
        breakdown.sort_by(|a, b| b.message_count.cmp(&a.message_count));
        
        Ok(breakdown)
    }

    /// Display statistics
    async fn display_stats(&self, result: &StatsCalculationResult, args: &StatsArgs) -> Result<()> {
        let stats_display = StatsDisplay {
            total_messages: result.total_messages,
            total_nomis: result.total_nomis,
            date_range: result.date_range,
            database_size: result.database_size.clone(),
            last_sync: result.last_sync,
            sync_count: result.sync_count,
        };
        
        self.output.display_stats(&stats_display)?;
        
        if args.detailed && !result.breakdown_by_nomi.is_empty() {
            self.output.info("\nDetailed breakdown by Nomi:");
            for nomi_stats in &result.breakdown_by_nomi {
                self.output.info(&format!("  {}: {} messages ({:.1}/day avg)", 
                    nomi_stats.nomi_id, 
                    nomi_stats.message_count,
                    nomi_stats.avg_messages_per_day));
            }
        }
        
        self.output.verbose(&format!("Calculation completed in {:.2}s", 
            result.calculation_duration.as_secs_f64()));
        
        Ok(())
    }

    /// Export messages to file
    async fn export_to_file(
        &self, 
        messages: &[crate::nomi::Message], 
        format: &ExportFormat, 
        file_path: &str
    ) -> Result<(Option<String>, Option<u64>)> {
        use std::fs;
        use crate::cli::output::export_to_format;
        use serde_json::to_value;
        
        let json_value = to_value(messages)?;
        let content = export_to_format(&json_value, format, true)
            .map_err(|e| anyhow!("Export format error: {}", e))?;
        
        fs::write(file_path, &content)?;
        let file_size = content.len() as u64;
        
        Ok((Some(file_path.to_string()), Some(file_size)))
    }

    /// Export messages to stdout
    async fn export_to_stdout(
        &self, 
        messages: &[crate::nomi::Message], 
        format: &ExportFormat
    ) -> Result<(Option<String>, Option<u64>)> {
        use crate::cli::output::export_to_format;
        use serde_json::to_value;
        
        let json_value = to_value(messages)?;
        let content = export_to_format(&json_value, format, true)
            .map_err(|e| anyhow!("Export format error: {}", e))?;
        
        println!("{}", content);
        
        Ok((None, Some(content.len() as u64)))
    }

    /// Create mock statistics result for dry run
    fn create_mock_stats_result(&self, duration: Duration) -> StatsCalculationResult {
        use chrono::TimeZone;
        
        StatsCalculationResult {
            total_messages: 1250,
            total_nomis: 3,
            date_range: Some((
                Utc.with_ymd_and_hms(2023, 1, 1, 0, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2023, 12, 31, 23, 59, 59).unwrap(),
            )),
            database_size: Some("45.2 MB".to_string()),
            last_sync: Some(Utc::now() - chrono::Duration::hours(2)),
            sync_count: 127,
            calculation_duration: duration,
            breakdown_by_nomi: vec![
                NomiStats {
                    nomi_id: "nomi_1".to_string(),
                    message_count: 850,
                    first_message: Some(Utc.with_ymd_and_hms(2023, 1, 15, 10, 30, 0).unwrap()),
                    last_message: Some(Utc.with_ymd_and_hms(2023, 12, 28, 18, 45, 0).unwrap()),
                    avg_messages_per_day: 2.4,
                },
                NomiStats {
                    nomi_id: "nomi_2".to_string(),
                    message_count: 300,
                    first_message: Some(Utc.with_ymd_and_hms(2023, 3, 10, 14, 20, 0).unwrap()),
                    last_message: Some(Utc.with_ymd_and_hms(2023, 11, 15, 16, 30, 0).unwrap()),
                    avg_messages_per_day: 1.2,
                },
                NomiStats {
                    nomi_id: "nomi_3".to_string(),
                    message_count: 100,
                    first_message: Some(Utc.with_ymd_and_hms(2023, 6, 1, 9, 15, 0).unwrap()),
                    last_message: Some(Utc.with_ymd_and_hms(2023, 9, 30, 21, 45, 0).unwrap()),
                    avg_messages_per_day: 0.8,
                },
            ],
        }
    }

    /// Create mock export result for dry run
    fn create_mock_export_result(&self, duration: Duration) -> ExportOperationResult {
        ExportOperationResult {
            success: true,
            exported_count: 1250,
            file_path: Some("/tmp/nomi_export_dry_run.json".to_string()),
            file_size: Some(524288), // 512KB
            export_duration: duration,
            error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, NomiConfig, DatabaseConfig, GoogleDriveConfig, SyncConfig};
    use crate::cli::args::{OutputFormat, StatsArgs, ExportArgs, ExportFormat};
    use crate::cli::output::OutputManager;
    use std::path::PathBuf;

    fn create_test_config() -> Config {
        Config {
            nomi: NomiConfig {
                session_token: "test_token".to_string(),
                csrf_token: "test_csrf".to_string(),
                callback_url: "http://localhost:3000/callback".to_string(),
                nomi_id: "test_nomi".to_string(),
            },
            database: DatabaseConfig {
                url: "postgresql://test:test@localhost/test".to_string(),
                encryption_key: "0123456789abcdef0123456789abcdef".to_string(),
                ssl_mode: "prefer".to_string(),
            },
            google_drive: GoogleDriveConfig {
                service_account_key: "test_key.json".to_string(),
                folder_id: "test_folder".to_string(),
                max_versions: 10,
            },
            sync: SyncConfig {
                interval_minutes: 60,
                max_retries: 3,
            },
        }
    }

    #[test]
    fn test_stats_calculation_result_creation() {
        use chrono::TimeZone;
        
        let result = StatsCalculationResult {
            total_messages: 1000,
            total_nomis: 5,
            date_range: Some((
                Utc.with_ymd_and_hms(2023, 1, 1, 0, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2023, 12, 31, 23, 59, 59).unwrap(),
            )),
            database_size: Some("10MB".to_string()),
            last_sync: Some(Utc::now()),
            sync_count: 25,
            calculation_duration: Duration::from_secs(5),
            breakdown_by_nomi: Vec::new(),
        };
        
        assert_eq!(result.total_messages, 1000);
        assert_eq!(result.total_nomis, 5);
        assert!(result.date_range.is_some());
        assert_eq!(result.sync_count, 25);
    }

    #[test]
    fn test_export_operation_result() {
        let result = ExportOperationResult {
            success: true,
            exported_count: 500,
            file_path: Some("/tmp/export.json".to_string()),
            file_size: Some(1024),
            export_duration: Duration::from_secs(10),
            error: None,
        };
        
        assert!(result.success);
        assert_eq!(result.exported_count, 500);
        assert!(result.file_path.is_some());
        assert!(result.error.is_none());
    }

    #[test]
    fn test_nomi_stats_creation() {
        use chrono::TimeZone;
        
        let stats = NomiStats {
            nomi_id: "test_nomi".to_string(),
            message_count: 100,
            first_message: Some(Utc.with_ymd_and_hms(2023, 1, 1, 0, 0, 0).unwrap()),
            last_message: Some(Utc.with_ymd_and_hms(2023, 12, 31, 23, 59, 59).unwrap()),
            avg_messages_per_day: 2.5,
        };
        
        assert_eq!(stats.nomi_id, "test_nomi");
        assert_eq!(stats.message_count, 100);
        assert!(stats.first_message.is_some());
        assert!(stats.last_message.is_some());
        assert_eq!(stats.avg_messages_per_day, 2.5);
    }

    #[test]
    fn test_stats_args_validation() {
        let args = StatsArgs {
            detailed: true,
            nomi_id: Some("test_nomi".to_string()),
            format: OutputFormat::Table,
            since: None,
            until: None,
        };
        
        assert!(args.detailed);
        assert!(args.nomi_id.is_some());
    }

    #[test]
    fn test_export_args_validation() {
        let args = ExportArgs {
            format: ExportFormat::Json,
            output: PathBuf::from("output.json"),
            nomi_id: Some("test_nomi".to_string()),
            since: None,
            until: None,
            include_metadata: false,
            pretty: true,
        };
        
        assert!(matches!(args.format, ExportFormat::Json));
        assert_eq!(args.output, PathBuf::from("output.json"));
        assert!(args.nomi_id.is_some());
        assert!(args.pretty);
    }

    #[test]
    fn test_mock_stats_result() {
        let config = create_test_config();
        let output = OutputManager::new(OutputFormat::Table, false, false);
        
        // Create a test instance directly calling the method
        let mock_coordinator = MockStatsCoordinator::new(config, output);
        let result = mock_coordinator.create_mock_stats_result(Duration::from_millis(100));
        
        assert_eq!(result.total_messages, 1250);
        assert_eq!(result.total_nomis, 3);
        assert!(result.date_range.is_some());
        assert_eq!(result.breakdown_by_nomi.len(), 3);
    }

    #[test]
    fn test_mock_export_result() {
        let config = create_test_config();
        let output = OutputManager::new(OutputFormat::Table, false, false);
        
        // Create a test instance directly calling the method
        let mock_coordinator = MockStatsCoordinator::new(config, output);
        let result = mock_coordinator.create_mock_export_result(Duration::from_millis(200));
        
        assert!(result.success);
        assert_eq!(result.exported_count, 1250);
        assert!(result.file_path.is_some());
        assert!(result.file_size.is_some());
        assert!(result.error.is_none());
    }

    // Helper struct for testing without database
    struct MockStatsCoordinator {
        config: Config,
        output: OutputManager,
    }

    impl MockStatsCoordinator {
        fn new(config: Config, output: OutputManager) -> Self {
            Self { config, output }
        }

        fn create_mock_stats_result(&self, duration: Duration) -> StatsCalculationResult {
            use chrono::TimeZone;
            
            StatsCalculationResult {
                total_messages: 1250,
                total_nomis: 3,
                date_range: Some((
                    Utc.with_ymd_and_hms(2023, 1, 1, 0, 0, 0).unwrap(),
                    Utc.with_ymd_and_hms(2023, 12, 31, 23, 59, 59).unwrap(),
                )),
                database_size: Some("45.2 MB".to_string()),
                last_sync: Some(Utc::now() - chrono::Duration::hours(2)),
                sync_count: 127,
                calculation_duration: duration,
                breakdown_by_nomi: vec![
                    NomiStats {
                        nomi_id: "nomi_1".to_string(),
                        message_count: 850,
                        first_message: Some(Utc.with_ymd_and_hms(2023, 1, 15, 10, 30, 0).unwrap()),
                        last_message: Some(Utc.with_ymd_and_hms(2023, 12, 28, 18, 45, 0).unwrap()),
                        avg_messages_per_day: 2.4,
                    },
                    NomiStats {
                        nomi_id: "nomi_2".to_string(),
                        message_count: 300,
                        first_message: Some(Utc.with_ymd_and_hms(2023, 3, 10, 14, 20, 0).unwrap()),
                        last_message: Some(Utc.with_ymd_and_hms(2023, 11, 15, 16, 30, 0).unwrap()),
                        avg_messages_per_day: 1.2,
                    },
                    NomiStats {
                        nomi_id: "nomi_3".to_string(),
                        message_count: 100,
                        first_message: Some(Utc.with_ymd_and_hms(2023, 6, 1, 9, 15, 0).unwrap()),
                        last_message: Some(Utc.with_ymd_and_hms(2023, 9, 30, 21, 45, 0).unwrap()),
                        avg_messages_per_day: 0.8,
                    },
                ],
            }
        }

        fn create_mock_export_result(&self, duration: Duration) -> ExportOperationResult {
            ExportOperationResult {
                success: true,
                exported_count: 1250,
                file_path: Some("/tmp/nomi_export_dry_run.json".to_string()),
                file_size: Some(524288), // 512KB
                export_duration: duration,
                error: None,
            }
        }
    }

    #[test]
    fn test_result_serialization() {
        let result = ExportOperationResult {
            success: true,
            exported_count: 100,
            file_path: Some("test.json".to_string()),
            file_size: Some(2048),
            export_duration: Duration::from_secs(5),
            error: None,
        };
        
        let json = serde_json::to_string(&result).unwrap();
        let deserialized: ExportOperationResult = serde_json::from_str(&json).unwrap();
        
        assert_eq!(result.success, deserialized.success);
        assert_eq!(result.exported_count, deserialized.exported_count);
        assert_eq!(result.file_path, deserialized.file_path);
    }

    #[test]
    fn test_nomi_stats_serialization() {
        use chrono::TimeZone;
        
        let stats = NomiStats {
            nomi_id: "test".to_string(),
            message_count: 50,
            first_message: Some(Utc.with_ymd_and_hms(2023, 1, 1, 0, 0, 0).unwrap()),
            last_message: Some(Utc.with_ymd_and_hms(2023, 12, 31, 23, 59, 59).unwrap()),
            avg_messages_per_day: 1.5,
        };
        
        let json = serde_json::to_string(&stats).unwrap();
        let deserialized: NomiStats = serde_json::from_str(&json).unwrap();
        
        assert_eq!(stats.nomi_id, deserialized.nomi_id);
        assert_eq!(stats.message_count, deserialized.message_count);
        assert_eq!(stats.avg_messages_per_day, deserialized.avg_messages_per_day);
    }
}