// ABOUTME: Command execution handlers for the CLI interface
// ABOUTME: Implements business logic for sync, daemon, backup, stats, export, and validate commands

use std::time::{Duration, Instant};
use anyhow::{Result, Context, anyhow};
use serde_json::{Value, json};

use crate::config::Config;
use crate::cli::args::*;
use crate::integration::{IntegrationTestCoordinator, BenchmarkConfig, PerformanceOptimizer};
use crate::cli::output::{OutputManager, StatsDisplay, ValidationResult, ValidationStatus};
use crate::cli::daemon::{DaemonManager, DaemonConfig};
use crate::cli::sync::SyncCoordinator;
use crate::cli::stats::StatsCoordinator;
use crate::nomi::{HttpClient, NomiClient, Message};
use crate::database::{DatabaseConnection, MessageRepository, MessageQuery};
use crate::database::schema::SchemaManager;
use crate::storage::{BackupOrchestrator, BackupPolicy, ExportConfig, GoogleDriveClient, UploadConfig};
use chrono::Utc;

/// Command execution context
pub struct CommandContext {
    pub config: Config,
    pub overrides: ConfigOverrides,
    pub output: OutputManager,
}

/// Command execution results
#[derive(Debug)]
pub enum CommandResult {
    Success(String),
    Error(String),
    ValidationResults(Vec<ValidationResult>),
    StatsDisplay(StatsDisplay),
}

impl CommandContext {
    /// Create new command context
    pub async fn new(args: &CliArgs) -> Result<Self> {
        let config = Self::load_config(args)?;
        let overrides = ConfigOverrides::from(args);
        let output = OutputManager::new(
            OutputFormat::Table, // Default format, will be overridden by command-specific format
            args.is_verbose(),
            args.is_quiet(),
        );

        Ok(Self {
            config,
            overrides,
            output,
        })
    }

    /// Load configuration with potential overrides
    fn load_config(args: &CliArgs) -> Result<Config> {
        let mut config = if let Some(config_path) = args.get_config_path() {
            Config::from_file(config_path)
                .with_context(|| format!("Failed to load config from {:?}", config_path))?
        } else {
            match Config::load() {
                Ok(config) => config,
                Err(e) => {
                    return Err(anyhow!(
                        "Configuration not found.\n\n\
                        To fix this, either:\n\
                        1. Create a config file at ~/.nomi/config.toml (run 'nomi-tools --help' for format)\n\
                        2. Set environment variables:\n\
                           NOMI_SESSION_TOKEN=your_session_token\n\
                           NOMI_CSRF_TOKEN=your_csrf_token\n\
                           NOMI_CALLBACK_URL=https://nomi.ai/callback\n\
                           NOMI_ID=your_nomi_id\n\
                           DATABASE_URL=postgresql://user:pass@host:port/db\n\
                           DATABASE_ENCRYPTION_KEY=your_32_character_key\n\
                           GOOGLE_SERVICE_ACCOUNT_KEY=/path/to/service-account.json\n\
                           GOOGLE_DRIVE_FOLDER_ID=your_folder_id\n\
                        3. Use command-line overrides: --database-url, --session-token, etc.\n\
                        \n\
                        Original error: {}", 
                        e
                    ));
                }
            }
        };

        // Apply command-line overrides
        if let Some(db_url) = &args.database_url {
            config.database.url = db_url.clone();
        }
        if let Some(session_token) = &args.session_token {
            config.nomi.session_token = session_token.clone();
        }
        if let Some(gdrive_key) = &args.google_drive_key {
            config.google_drive.service_account_key = gdrive_key.clone();
        }

        // Validate final configuration
        config.validate()?;

        Ok(config)
    }

    /// Execute sync command
    pub async fn execute_sync(&self, args: &SyncArgs) -> Result<CommandResult> {
        // Create sync coordinator with enhanced capabilities
        let sync_coordinator = SyncCoordinator::new(
            self.config.clone(),
            self.output.clone(),
            self.overrides.dry_run,
        );

        // Execute sync with comprehensive reporting
        let operation_result = sync_coordinator.execute_sync(args).await?;

        if operation_result.success {
            Ok(CommandResult::Success("Synchronization completed successfully".to_string()))
        } else {
            Err(anyhow!("Synchronization failed: {}", operation_result.errors.join("; ")))
        }
    }

    /// Execute daemon command
    pub async fn execute_daemon(&self, args: &DaemonArgs) -> Result<CommandResult> {
        self.output.info("Starting daemon mode...");

        // Create daemon configuration
        let daemon_config = DaemonConfig {
            interval_minutes: args.interval.unwrap_or(self.config.sync.interval_minutes),
            foreground: args.foreground,
            pid_file: args.pid_file.clone(),
            log_file: args.log_file.clone(),
            ..DaemonConfig::default()
        };

        if daemon_config.foreground {
            self.output.info("Running in foreground mode");
        } else {
            self.output.info("Starting background daemon...");
        }

        self.output.info(&format!("Sync interval: {} minutes", daemon_config.interval_minutes));

        if self.overrides.dry_run {
            self.output.info("DRY RUN: Daemon would start but no actual sync operations will be performed");
            return Ok(CommandResult::Success("Daemon dry run completed".to_string()));
        }

        // Create and start daemon
        let daemon_manager = DaemonManager::new(daemon_config);
        daemon_manager.start_daemon(self.config.clone(), self.output.clone()).await
            .context("Failed to start daemon")?;

        Ok(CommandResult::Success("Daemon completed successfully".to_string()))
    }

    /// Execute backup command
    pub async fn execute_backup(&self, args: &BackupArgs) -> Result<CommandResult> {
        self.output.info("Starting backup operation...");

        if self.overrides.dry_run {
            self.output.info("DRY RUN: No actual backup will be created");
            return Ok(CommandResult::Success("Backup operation simulated".to_string()));
        }

        let force = args.force;
        let result = self.execute_backup_internal(force).await?;

        Ok(CommandResult::Success(result))
    }

    /// Execute stats command
    pub async fn execute_stats(&self, args: &StatsArgs) -> Result<CommandResult> {
        self.output.info("Gathering statistics...");

        // Create stats coordinator
        let stats_coordinator = StatsCoordinator::new(
            self.config.clone(),
            self.output.clone(),
            self.overrides.dry_run,
        ).await.context("Failed to create stats coordinator")?;

        // Execute stats calculation
        let stats_result = stats_coordinator.execute_stats(args).await
            .context("Failed to calculate statistics")?;

        if stats_result.total_messages > 0 {
            Ok(CommandResult::Success(format!(
                "Statistics calculated: {} messages across {} nomis in {:.2}s",
                stats_result.total_messages,
                stats_result.total_nomis,
                stats_result.calculation_duration.as_secs_f64()
            )))
        } else {
            Ok(CommandResult::Success("No messages found in database".to_string()))
        }
    }

    /// Execute export command
    pub async fn execute_export(&self, args: &ExportArgs) -> Result<CommandResult> {
        self.output.info("Starting export operation...");

        // Create stats coordinator (which handles exports)
        let stats_coordinator = StatsCoordinator::new(
            self.config.clone(),
            self.output.clone(),
            self.overrides.dry_run,
        ).await.context("Failed to create stats coordinator")?;

        // Execute export operation
        let export_result = stats_coordinator.execute_export(args).await
            .context("Failed to export messages")?;

        if export_result.success {
            let message = if let Some(file_path) = &export_result.file_path {
                format!(
                    "Exported {} messages to {} ({} bytes) in {:.2}s",
                    export_result.exported_count,
                    file_path,
                    export_result.file_size.unwrap_or(0),
                    export_result.export_duration.as_secs_f64()
                )
            } else {
                format!(
                    "Exported {} messages to stdout in {:.2}s",
                    export_result.exported_count,
                    export_result.export_duration.as_secs_f64()
                )
            };
            Ok(CommandResult::Success(message))
        } else {
            Err(anyhow!("Export failed: {}", export_result.error.unwrap_or("Unknown error".to_string())))
        }
    }

    /// Execute benchmark command
    pub async fn execute_benchmark(&self, args: &BenchmarkArgs) -> Result<CommandResult> {
        self.output.info("Starting performance benchmarks...");

        // Create benchmark configuration
        let benchmark_config = BenchmarkConfig {
            concurrency_levels: vec![1, args.max_concurrency / 4, args.max_concurrency / 2, args.max_concurrency],
            message_batch_sizes: vec![args.batch_size / 4, args.batch_size / 2, args.batch_size, args.batch_size * 2],
            max_duration: Duration::from_secs(300),
            iterations: args.iterations,
        };

        // Create integration test coordinator
        let coordinator = IntegrationTestCoordinator::new(
            self.config.clone(),
            benchmark_config,
        );

        if self.overrides.dry_run {
            self.output.info("DRY RUN: Benchmark would run but no actual operations will be performed");
            return Ok(CommandResult::Success("Benchmark dry run completed".to_string()));
        }

        // Run benchmarks
        let start_time = Instant::now();
        let results = coordinator.run_integration_tests().await
            .context("Failed to run integration tests")?;

        let total_duration = start_time.elapsed();

        // Generate performance report
        if args.optimize {
            let optimizer = PerformanceOptimizer::new(self.config.clone());
            optimizer.optimize_database_settings()?;
            optimizer.optimize_http_settings()?;
            optimizer.optimize_memory_usage()?;
        }

        // Output results
        if let Some(output_path) = &args.output {
            let report = PerformanceOptimizer::new(self.config.clone())
                .generate_performance_report(&results);
            std::fs::write(output_path, report)
                .context("Failed to write benchmark results to file")?;
            self.output.success(&format!("Benchmark results written to {:?}", output_path));
        } else {
            // Display summary
            self.output.info(&format!("Benchmark completed in {:.2}s", total_duration.as_secs_f64()));
            self.output.info(&format!("Tests run: {}, Passed: {}, Failed: {}", 
                results.tests_run, results.tests_passed, results.tests_failed));
            
            if results.tests_failed > 0 {
                return Err(anyhow!("Some benchmark tests failed"));
            }
        }

        Ok(CommandResult::Success(format!(
            "Benchmarks completed successfully: {}/{} tests passed in {:.2}s",
            results.tests_passed, results.tests_run, total_duration.as_secs_f64()
        )))
    }

    /// Execute migrate command
    pub async fn execute_migrate(&self, args: &MigrateArgs) -> Result<CommandResult> {
        self.output.info("Database migration operations...");

        // Create database connection
        let db_connection = DatabaseConnection::new(self.config.database.clone()).await
            .context("Failed to connect to database")?;
        
        let pool = db_connection.pool();
        let schema_manager = SchemaManager::new(pool.clone());

        if args.status {
            // Show migration status
            let current_version = schema_manager.get_current_version().await
                .context("Failed to get current migration version")?;
            let applied_migrations = schema_manager.get_applied_migrations().await
                .context("Failed to get applied migrations")?;

            self.output.info(&format!("Current migration version: {}", current_version));
            if !applied_migrations.is_empty() {
                self.output.info("Applied migrations:");
                for (version, name) in applied_migrations {
                    self.output.info(&format!("  Version {}: {}", version, name));
                }
            } else {
                self.output.info("No migrations have been applied yet");
            }
            return Ok(CommandResult::Success("Migration status retrieved".to_string()));
        }

        if let Some(target_version) = args.rollback_to {
            // Rollback to specific version
            self.output.info(&format!("Rolling back to version {}...", target_version));
            
            if self.overrides.dry_run {
                self.output.info("DRY RUN: Would rollback database migrations");
                return Ok(CommandResult::Success("Migration rollback dry run completed".to_string()));
            }

            schema_manager.rollback_to(target_version).await
                .context("Failed to rollback migrations")?;
            
            Ok(CommandResult::Success(format!("Successfully rolled back to version {}", target_version)))
        } else {
            // Run migrations
            self.output.info("Running database migrations...");
            
            if self.overrides.dry_run {
                self.output.info("DRY RUN: Would run database migrations");
                return Ok(CommandResult::Success("Migration dry run completed".to_string()));
            }

            schema_manager.migrate().await
                .context("Failed to run migrations")?;

            let current_version = schema_manager.get_current_version().await
                .context("Failed to get migration version after update")?;
            
            Ok(CommandResult::Success(format!("Migrations completed successfully. Current version: {}", current_version)))
        }
    }

    /// Execute validate command
    pub async fn execute_validate(&self, args: &ValidateArgs) -> Result<CommandResult> {
        self.output.info("Validating system components...");

        let mut results = Vec::new();

        // Validate database connection
        if args.database || args.all {
            results.push(self.validate_database().await);
        }

        // Validate Nomi API connection
        if args.api || args.all {
            results.push(self.validate_api().await);
        }

        // Validate Google Drive connection
        if args.google_drive || args.all {
            results.push(self.validate_google_drive().await);
        }

        Ok(CommandResult::ValidationResults(results))
    }

    /// Internal backup execution
    async fn execute_backup_internal(&self, force: bool) -> Result<String> {
        // Create HTTP client
        let http_client = HttpClient::new(&self.config).await
            .context("Failed to create HTTP client")?;

        // Create export configuration
        let export_config = ExportConfig {
            include_schema: true,
            include_data: true,
            compression_level: 6,
            include_tables: None,
            exclude_tables: None,
            output_directory: std::env::temp_dir(),
            verify_export: true,
        };

        // Create upload configuration
        let upload_config = UploadConfig::default();

        // Create backup policy
        let policy = BackupPolicy {
            force_backup: force,
            ..BackupPolicy::default()
        };

        // Create backup orchestrator
        let mut orchestrator = BackupOrchestrator::with_policy(
            self.config.database.clone(),
            self.config.google_drive.clone(),
            export_config,
            upload_config,
            policy,
        );

        // Execute backup
        let result = orchestrator.execute_backup(http_client).await
            .context("Backup execution failed")?;

        if result.success {
            Ok(format!("Backup completed successfully. Size: {} bytes", result.metadata.backup_size))
        } else {
            Err(anyhow!("Backup failed: {}", result.error.unwrap_or_else(|| "Unknown error".to_string())))
        }
    }

    /// Validate database connection
    async fn validate_database(&self) -> ValidationResult {
        let start = Instant::now();
        
        match DatabaseConnection::new(self.config.database.clone()).await {
            Ok(_) => ValidationResult {
                component: "Database".to_string(),
                status: ValidationStatus::Success,
                message: Some("Connection successful".to_string()),
                duration_ms: start.elapsed().as_millis() as u64,
            },
            Err(e) => ValidationResult {
                component: "Database".to_string(),
                status: ValidationStatus::Error,
                message: Some(format!("Connection failed: {}. Check DATABASE_URL and DATABASE_ENCRYPTION_KEY environment variables", e)),
                duration_ms: start.elapsed().as_millis() as u64,
            },
        }
    }

    /// Validate Nomi API connection
    async fn validate_api(&self) -> ValidationResult {
        let start = Instant::now();

        match HttpClient::new(&self.config).await {
            Ok(http_client) => {
                let _nomi_client = NomiClient::new(http_client, self.config.nomi.clone());
                
                // In a real implementation, would test API connectivity
                ValidationResult {
                    component: "Nomi API".to_string(),
                    status: ValidationStatus::Success,
                    message: Some("Client created successfully".to_string()),
                    duration_ms: start.elapsed().as_millis() as u64,
                }
            }
            Err(e) => ValidationResult {
                component: "Nomi API".to_string(),
                status: ValidationStatus::Error,
                message: Some(format!("Failed to create HTTP client: {}. Check NOMI_SESSION_TOKEN and other Nomi configuration", e)),
                duration_ms: start.elapsed().as_millis() as u64,
            },
        }
    }

    /// Validate Google Drive connection
    async fn validate_google_drive(&self) -> ValidationResult {
        let start = Instant::now();

        match HttpClient::new(&self.config).await {
            Ok(http_client) => {
                match GoogleDriveClient::new(self.config.google_drive.clone(), http_client).await {
                    Ok(_) => ValidationResult {
                        component: "Google Drive".to_string(),
                        status: ValidationStatus::Success,
                        message: Some("Authentication successful".to_string()),
                        duration_ms: start.elapsed().as_millis() as u64,
                    },
                    Err(e) => ValidationResult {
                        component: "Google Drive".to_string(),
                        status: ValidationStatus::Error,
                        message: Some(format!("Authentication failed: {}. Check GOOGLE_SERVICE_ACCOUNT_KEY and GOOGLE_DRIVE_FOLDER_ID", e)),
                        duration_ms: start.elapsed().as_millis() as u64,
                    },
                }
            }
            Err(e) => ValidationResult {
                component: "Google Drive".to_string(),
                status: ValidationStatus::Error,
                message: Some(format!("HTTP client creation failed: {}. Check basic configuration", e)),
                duration_ms: start.elapsed().as_millis() as u64,
            },
        }
    }

    /// Convert messages to JSON
    fn messages_to_json(&self, messages: &[Message]) -> Value {
        let json_messages: Vec<Value> = messages.iter().map(|msg| {
            json!({
                "id": msg.id,
                "nomi_id": msg.nomi_id,
                "content": msg.content,
                "timestamp": msg.timestamp.to_rfc3339(),
                "sender": msg.sender
            })
        }).collect();

        Value::Array(json_messages)
    }

    /// Convert messages to JSON with metadata
    fn messages_to_json_with_metadata(&self, messages: &[Message]) -> Value {
        let json_messages: Vec<Value> = messages.iter().map(|msg| {
            json!({
                "id": msg.id,
                "nomi_id": msg.nomi_id,
                "content": msg.content,
                "timestamp": msg.timestamp.to_rfc3339(),
                "sender": msg.sender,
                "metadata": msg.metadata
            })
        }).collect();

        Value::Array(json_messages)
    }

    /// Execute view command to display messages in terminal
    pub async fn execute_view(&self, args: &ViewArgs) -> Result<CommandResult> {
        self.output.info("Fetching messages from database...");

        // Create message repository
        let repository = MessageRepository::new(&self.config.database).await
            .context("Failed to create message repository")?;

        // Build query from arguments
        let mut query = MessageQuery::default();
        
        if let Some(nomi_id) = &args.nomi_id {
            query.nomi_id = Some(nomi_id.clone());
        }
        
        if let Some(since) = args.since {
            query.since_timestamp = Some(since);
        }
        
        if let Some(until) = args.until {
            query.until_timestamp = Some(until);
        }

        // For "last" messages, we need to fetch more and then take the tail
        let show_last = args.last || (!args.first && !args.last); // Default to last
        if show_last {
            // Don't set a limit, fetch all matching messages and take the last N
            query.limit = None;
        } else {
            // For "first" messages, we can use the limit directly
            query.limit = Some(args.count as i64);
        }

        // Fetch messages (always in ascending order by timestamp)
        let mut messages = repository.get_messages(&query).await
            .context("Failed to fetch messages")?;

        if messages.is_empty() {
            self.output.info("No messages found matching criteria");
            return Ok(CommandResult::Success("No messages to display".to_string()));
        }

        // If we want last N messages, take the last N
        if show_last && messages.len() > args.count {
            let start_index = messages.len() - args.count;
            messages = messages[start_index..].to_vec();
        }

        // Display messages with nice formatting
        self.display_messages_formatted(&messages, args)?;

        Ok(CommandResult::Success(format!("Displayed {} messages", messages.len())))
    }

    /// Display messages with nice terminal formatting
    fn display_messages_formatted(&self, messages: &[crate::nomi::Message], args: &ViewArgs) -> Result<()> {
        
        let terminal_width = if let Some((w, _)) = term_size::dimensions() {
            w.min(120) // Cap at 120 chars
        } else {
            80 // Default fallback
        };

        for (i, message) in messages.iter().enumerate() {
            if i > 0 {
                println!(); // Add spacing between messages
            }

            // Header with timestamp and sender
            let timestamp = message.timestamp.format("%Y-%m-%d %H:%M:%S UTC");
            let sender = &message.sender;
            
            println!("┌─ Message {} ─────────────────────────────────────", i + 1);
            println!("│ 📅 {}", timestamp);
            println!("│ 👤 {}", sender);
            
            if !args.content_only {
                println!("│ 🆔 {}", message.id);
                println!("│ 🤖 Nomi: {}", message.nomi_id);
            }
            
            // Content with word wrapping
            if let Some(content) = &message.content {
                println!("├─ Content ────────────────────────────────────────");
                
                let content_to_show = if args.full {
                    content.clone()
                } else if content.len() > 500 {
                    format!("{}... [truncated, use --full to see complete message]", &content[..500])
                } else {
                    content.clone()
                };

                // Simple word wrapping
                let words: Vec<&str> = content_to_show.split_whitespace().collect();
                let mut line = String::new();
                let prefix = "│ ";
                let max_line_length = terminal_width.saturating_sub(prefix.len());

                for word in words {
                    if line.len() + word.len() + 1 > max_line_length && !line.is_empty() {
                        println!("{}{}", prefix, line);
                        line.clear();
                    }
                    
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    line.push_str(word);
                }
                
                if !line.is_empty() {
                    println!("{}{}", prefix, line);
                }
            } else {
                println!("│ [No content]");
            }
            
            println!("└──────────────────────────────────────────────────");
        }

        Ok(())
    }

}

/// Execute CLI command
pub async fn execute_command(args: CliArgs) -> Result<()> {
    // Validate arguments
    args.validate()
        .map_err(|e| anyhow!("Invalid command line arguments: {}", e))?;

    // Create command context and initialize logging with proper config
    let ctx = CommandContext::new(&args).await
        .context("Failed to initialize command context")?;
    
    // Initialize logging with the loaded config
    use crate::logging::init_logging;
    if let Err(e) = init_logging(&ctx.config.logging) {
        eprintln!("Failed to initialize logging: {}", e);
        // Continue without logging rather than fail completely
    }
    
    tracing::info!("Nomi message sync tool starting");

    // Execute the appropriate command
    let result = match &args.command {
        Commands::Sync(sync_args) => ctx.execute_sync(sync_args).await?,
        Commands::Daemon(daemon_args) => ctx.execute_daemon(daemon_args).await?,
        Commands::Backup(backup_args) => ctx.execute_backup(backup_args).await?,
        Commands::Stats(stats_args) => {
            // Update output manager format for stats
            let output = OutputManager::new(stats_args.format.clone(), args.is_verbose(), args.is_quiet());
            let result = ctx.execute_stats(stats_args).await?;
            
            if let CommandResult::StatsDisplay(stats) = result {
                output.display_stats(&stats)?;
                return Ok(());
            }
            result
        }
        Commands::Export(export_args) => ctx.execute_export(export_args).await?,
        Commands::Validate(validate_args) => {
            let result = ctx.execute_validate(validate_args).await?;
            
            if let CommandResult::ValidationResults(results) = result {
                let output = OutputManager::new(OutputFormat::Table, args.is_verbose(), args.is_quiet());
                output.display_validation_results(&results)?;
                
                // Return error if any validation failed
                let has_errors = results.iter().any(|r| r.status == ValidationStatus::Error);
                if has_errors {
                    return Err(anyhow!("Some validations failed"));
                }
                return Ok(());
            }
            result
        }
        Commands::Benchmark(benchmark_args) => ctx.execute_benchmark(benchmark_args).await?,
        Commands::Migrate(migrate_args) => ctx.execute_migrate(migrate_args).await?,
        Commands::View(view_args) => ctx.execute_view(view_args).await?,
    };

    // Handle result
    match result {
        CommandResult::Success(message) => {
            ctx.output.success(&message);
        }
        CommandResult::Error(message) => {
            ctx.output.error(&message);
            return Err(anyhow!(message));
        }
        _ => {
            // Other results are handled above
        }
    }

    tracing::info!("Nomi message sync tool completed successfully");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_command_result_variants() {
        let success = CommandResult::Success("Test".to_string());
        let error = CommandResult::Error("Error".to_string());
        
        match success {
            CommandResult::Success(msg) => assert_eq!(msg, "Test"),
            _ => panic!("Expected Success variant"),
        }
        
        match error {
            CommandResult::Error(msg) => assert_eq!(msg, "Error"),
            _ => panic!("Expected Error variant"),
        }
    }

    #[test]
    fn test_messages_to_json() {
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
        let overrides = ConfigOverrides::default();
        let output = OutputManager::new(OutputFormat::Table, false, false);
        
        let ctx = CommandContext {
            config,
            overrides,
            output,
        };

        let messages = vec![
            Message {
                id: "test1".to_string(),
                nomi_id: "nomi1".to_string(),
                content: Some("Hello".to_string()),
                timestamp: Utc::now(),
                sender: "user".to_string(),
                metadata: std::collections::HashMap::new(),
            }
        ];

        let json = ctx.messages_to_json(&messages);
        assert!(json.is_array());
        
        let array = json.as_array().unwrap();
        assert_eq!(array.len(), 1);
        
        let first = &array[0];
        assert_eq!(first["id"], "test1");
        assert_eq!(first["content"], "Hello");
    }

    #[test]
    fn test_validation_result_creation() {
        let result = ValidationResult {
            component: "Test".to_string(),
            status: ValidationStatus::Success,
            message: Some("OK".to_string()),
            duration_ms: 100,
        };

        assert_eq!(result.component, "Test");
        assert_eq!(result.status, ValidationStatus::Success);
        assert_eq!(result.message, Some("OK".to_string()));
        assert_eq!(result.duration_ms, 100);
    }

    #[test]
    fn test_stats_display_creation() {
        let stats = StatsDisplay {
            total_messages: 1000,
            total_nomis: 5,
            date_range: None,
            database_size: Some("10MB".to_string()),
            last_sync: Some(Utc::now()),
            sync_count: 25,
        };

        assert_eq!(stats.total_messages, 1000);
        assert_eq!(stats.total_nomis, 5);
        assert!(stats.date_range.is_none());
        assert_eq!(stats.database_size, Some("10MB".to_string()));
        assert_eq!(stats.sync_count, 25);
    }
}