// ABOUTME: Command-line argument definitions and parsing using clap
// ABOUTME: Defines CLI structure with subcommands and global options

use clap::{Parser, Subcommand, Args};
use std::path::PathBuf;
use chrono::{DateTime, Utc};

/// Nomi.ai message synchronization and backup tool
#[derive(Parser, Debug)]
#[command(name = "nomi-tools")]
#[command(about = "A CLI tool for synchronizing and backing up Nomi.ai messages")]
#[command(version = "0.1.0")]
#[command(long_about = None)]
pub struct CliArgs {
    /// Configuration file path
    #[arg(short, long, value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Enable verbose output
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// Enable quiet mode (minimal output)
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Override database URL
    #[arg(long)]
    pub database_url: Option<String>,

    /// Override Nomi session token
    #[arg(long)]
    pub session_token: Option<String>,

    /// Override Google Drive service account key
    #[arg(long)]
    pub google_drive_key: Option<String>,

    /// Dry run mode (don't make actual changes)
    #[arg(long, global = true)]
    pub dry_run: bool,

    #[command(subcommand)]
    pub command: Commands,
}

/// Available CLI commands
#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Perform one-time message synchronization
    Sync(SyncArgs),
    
    /// Run as daemon with scheduled synchronization
    Daemon(DaemonArgs),
    
    /// Create database backup and upload to Google Drive
    Backup(BackupArgs),
    
    /// Show statistics about synchronized messages
    Stats(StatsArgs),
    
    /// Export messages to various formats
    Export(ExportArgs),
    
    /// Validate configuration and test connections
    Validate(ValidateArgs),
    
    /// Run performance benchmarks and integration tests
    Benchmark(BenchmarkArgs),
    
    /// Run database migrations
    Migrate(MigrateArgs),
    
    /// View messages in terminal with nice formatting
    View(ViewArgs),
}

/// Arguments for sync command
#[derive(Args, Debug)]
pub struct SyncArgs {
    /// Nomi ID to sync (if not specified, sync all configured nomis)
    #[arg(long)]
    pub nomi_id: Option<String>,

    /// Force full sync instead of incremental
    #[arg(long)]
    pub full: bool,

    /// Maximum number of messages to sync
    #[arg(long)]
    pub limit: Option<u32>,

    /// Start sync from specific timestamp
    #[arg(long, value_parser = parse_datetime)]
    pub since: Option<DateTime<Utc>>,

    /// Skip backup after sync
    #[arg(long)]
    pub no_backup: bool,
}

/// Arguments for daemon command
#[derive(Args, Debug)]
pub struct DaemonArgs {
    /// Sync interval in minutes (overrides config)
    #[arg(long)]
    pub interval: Option<u32>,

    /// PID file path for daemon management
    #[arg(long)]
    pub pid_file: Option<PathBuf>,

    /// Log file path (stdout if not specified)
    #[arg(long)]
    pub log_file: Option<PathBuf>,

    /// Run in foreground (don't daemonize)
    #[arg(long)]
    pub foreground: bool,
}

/// Arguments for backup command
#[derive(Args, Debug)]
pub struct BackupArgs {
    /// Force backup even if no changes detected
    #[arg(long)]
    pub force: bool,

    /// Backup type
    #[arg(long, value_enum, default_value = "full")]
    pub backup_type: BackupType,

    /// Skip upload to Google Drive
    #[arg(long)]
    pub local_only: bool,

    /// Verify backup integrity
    #[arg(long)]
    pub verify: bool,

    /// Custom backup description
    #[arg(long)]
    pub description: Option<String>,
}

/// Backup type options
#[derive(clap::ValueEnum, Debug, Clone)]
pub enum BackupType {
    /// Full database backup (schema + data)
    Full,
    /// Data only backup
    Data,
    /// Schema only backup
    Schema,
}

/// Arguments for stats command
#[derive(Args, Debug)]
pub struct StatsArgs {
    /// Show stats for specific Nomi ID
    #[arg(long)]
    pub nomi_id: Option<String>,

    /// Show detailed statistics
    #[arg(long)]
    pub detailed: bool,

    /// Output format
    #[arg(long, value_enum, default_value = "table")]
    pub format: OutputFormat,

    /// Date range start
    #[arg(long, value_parser = parse_datetime)]
    pub since: Option<DateTime<Utc>>,

    /// Date range end  
    #[arg(long, value_parser = parse_datetime)]
    pub until: Option<DateTime<Utc>>,
}

/// Arguments for export command
#[derive(Args, Debug)]
pub struct ExportArgs {
    /// Output file path
    #[arg(short, long)]
    pub output: PathBuf,

    /// Export format
    #[arg(long, value_enum, default_value = "json")]
    pub format: ExportFormat,

    /// Nomi ID to export (all if not specified)
    #[arg(long)]
    pub nomi_id: Option<String>,

    /// Date range start
    #[arg(long, value_parser = parse_datetime)]
    pub since: Option<DateTime<Utc>>,

    /// Date range end
    #[arg(long, value_parser = parse_datetime)]
    pub until: Option<DateTime<Utc>>,

    /// Include message metadata
    #[arg(long)]
    pub include_metadata: bool,

    /// Pretty print JSON output
    #[arg(long)]
    pub pretty: bool,
}

/// Arguments for benchmark command
#[derive(Args, Debug)]
pub struct BenchmarkArgs {
    /// Run only database benchmarks
    #[arg(long)]
    pub database: bool,

    /// Run only HTTP client benchmarks
    #[arg(long)]
    pub http: bool,

    /// Run only sync operation benchmarks
    #[arg(long)]
    pub sync: bool,

    /// Run only backup operation benchmarks
    #[arg(long)]
    pub backup: bool,

    /// Run all benchmarks (default)
    #[arg(long)]
    pub all: bool,

    /// Maximum number of concurrent operations
    #[arg(long, default_value = "20")]
    pub max_concurrency: u32,

    /// Number of messages per batch for testing
    #[arg(long, default_value = "100")]
    pub batch_size: u32,

    /// Number of benchmark iterations
    #[arg(long, default_value = "3")]
    pub iterations: u32,

    /// Output benchmark results to file
    #[arg(long)]
    pub output: Option<PathBuf>,

    /// Generate performance optimization suggestions
    #[arg(long)]
    pub optimize: bool,
}

/// Arguments for migrate command
#[derive(Args, Debug)]
pub struct MigrateArgs {
    /// Show migration status without applying
    #[arg(long)]
    pub status: bool,

    /// Rollback to specific version
    #[arg(long)]
    pub rollback_to: Option<i32>,

    /// Force migration even if version conflicts
    #[arg(long)]
    pub force: bool,
}

/// Arguments for validate command
#[derive(Args, Debug)]
pub struct ValidateArgs {
    /// Test database connection
    #[arg(long)]
    pub database: bool,

    /// Test Nomi API connection
    #[arg(long)]
    pub api: bool,

    /// Test Google Drive connection
    #[arg(long)]
    pub google_drive: bool,

    /// Test all connections (default)
    #[arg(long)]
    pub all: bool,
}

/// Output format options
#[derive(clap::ValueEnum, Debug, Clone)]
pub enum OutputFormat {
    /// Human-readable table
    Table,
    /// JSON format
    Json,
    /// CSV format
    Csv,
    /// YAML format
    Yaml,
}

/// Export format options
#[derive(clap::ValueEnum, Debug, Clone)]
pub enum ExportFormat {
    /// JSON format
    Json,
    /// CSV format
    Csv,
    /// SQL insert statements
    Sql,
}

/// Configuration override options
#[derive(Debug, Clone, Default)]
pub struct ConfigOverrides {
    pub database_url: Option<String>,
    pub session_token: Option<String>,
    pub google_drive_key: Option<String>,
    pub verbose: bool,
    pub quiet: bool,
    pub dry_run: bool,
}

impl From<&CliArgs> for ConfigOverrides {
    fn from(args: &CliArgs) -> Self {
        Self {
            database_url: args.database_url.clone(),
            session_token: args.session_token.clone(),
            google_drive_key: args.google_drive_key.clone(),
            verbose: args.verbose,
            quiet: args.quiet,
            dry_run: args.dry_run,
        }
    }
}

/// Parse datetime string in various formats
fn parse_datetime(s: &str) -> Result<DateTime<Utc>, String> {
    // Try ISO 8601 format first
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.with_timezone(&Utc));
    }
    
    // Try common date formats
    let formats = [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d",
        "%m/%d/%Y %H:%M:%S",
        "%m/%d/%Y %H:%M",
        "%m/%d/%Y",
    ];
    
    for format in &formats {
        if let Ok(naive_dt) = chrono::NaiveDateTime::parse_from_str(s, format) {
            return Ok(naive_dt.and_utc());
        }
        if let Ok(naive_date) = chrono::NaiveDate::parse_from_str(s, format) {
            return Ok(naive_date.and_hms_opt(0, 0, 0).unwrap().and_utc());
        }
    }
    
    Err(format!("Unable to parse datetime: {}", s))
}

impl CliArgs {
    /// Parse command line arguments
    pub fn parse_args() -> Self {
        Self::parse()
    }

    /// Validate argument combinations
    pub fn validate(&self) -> Result<(), String> {
        // Validate conflicting options
        if self.verbose && self.quiet {
            return Err("Cannot specify both --verbose and --quiet".to_string());
        }

        // Validate subcommand specific arguments
        match &self.command {
            Commands::Export(args) => {
                if args.since.is_some() && args.until.is_some() {
                    if args.since.unwrap() >= args.until.unwrap() {
                        return Err("--since must be before --until".to_string());
                    }
                }
            }
            Commands::Stats(args) => {
                if args.since.is_some() && args.until.is_some() {
                    if args.since.unwrap() >= args.until.unwrap() {
                        return Err("--since must be before --until".to_string());
                    }
                }
            }
            Commands::Validate(args) => {
                if !args.database && !args.api && !args.google_drive && !args.all {
                    return Err("Must specify at least one validation option or --all".to_string());
                }
            }
            Commands::Benchmark(args) => {
                if !args.database && !args.http && !args.sync && !args.backup && !args.all {
                    return Err("Must specify at least one benchmark type or --all".to_string());
                }
                if args.max_concurrency == 0 {
                    return Err("--max-concurrency must be greater than 0".to_string());
                }
                if args.batch_size == 0 {
                    return Err("--batch-size must be greater than 0".to_string());
                }
                if args.iterations == 0 {
                    return Err("--iterations must be greater than 0".to_string());
                }
            }
            _ => {}
        }

        Ok(())
    }

    /// Get effective configuration file path
    pub fn get_config_path(&self) -> Option<&PathBuf> {
        self.config.as_ref()
    }

    /// Check if running in verbose mode
    pub fn is_verbose(&self) -> bool {
        self.verbose && !self.quiet
    }

    /// Check if running in quiet mode
    pub fn is_quiet(&self) -> bool {
        self.quiet
    }
}

impl Default for ValidateArgs {
    fn default() -> Self {
        Self {
            database: false,
            api: false,
            google_drive: false,
            all: true,
        }
    }
}

impl Default for BenchmarkArgs {
    fn default() -> Self {
        Self {
            database: false,
            http: false,
            sync: false,
            backup: false,
            all: true,
            max_concurrency: 20,
            batch_size: 100,
            iterations: 3,
            output: None,
            optimize: false,
        }
    }
}

/// Arguments for view command
#[derive(Args, Debug)]
pub struct ViewArgs {
    /// Number of messages to display
    #[arg(short, long, default_value = "10")]
    pub count: usize,

    /// Show first N messages (default) or last N messages
    #[arg(long, conflicts_with = "last")]
    pub first: bool,

    /// Show last N messages
    #[arg(long, conflicts_with = "first")]
    pub last: bool,

    /// Nomi ID to filter messages
    #[arg(long)]
    pub nomi_id: Option<String>,

    /// Show messages since this date
    #[arg(long, value_parser = parse_datetime)]
    pub since: Option<DateTime<Utc>>,

    /// Show messages until this date
    #[arg(long, value_parser = parse_datetime)]
    pub until: Option<DateTime<Utc>>,

    /// Show full message content (no truncation)
    #[arg(long)]
    pub full: bool,

    /// Show only message content (no metadata)
    #[arg(long)]
    pub content_only: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use chrono::{Datelike, Timelike};

    #[test]
    fn test_cli_args_parsing() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "--verbose",
            "sync",
            "--full",
        ]).unwrap();

        assert!(args.verbose);
        assert!(!args.quiet);
        assert!(matches!(args.command, Commands::Sync(_)));
    }

    #[test]
    fn test_sync_args() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "sync",
            "--nomi-id", "test123",
            "--full",
            "--limit", "100",
        ]).unwrap();

        if let Commands::Sync(sync_args) = args.command {
            assert_eq!(sync_args.nomi_id, Some("test123".to_string()));
            assert!(sync_args.full);
            assert_eq!(sync_args.limit, Some(100));
        } else {
            panic!("Expected Sync command");
        }
    }

    #[test]
    fn test_daemon_args() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "daemon",
            "--interval", "30",
            "--foreground",
        ]).unwrap();

        if let Commands::Daemon(daemon_args) = args.command {
            assert_eq!(daemon_args.interval, Some(30));
            assert!(daemon_args.foreground);
        } else {
            panic!("Expected Daemon command");
        }
    }

    #[test]
    fn test_backup_args() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "backup",
            "--force",
            "--backup-type", "data",
            "--verify",
        ]).unwrap();

        if let Commands::Backup(backup_args) = args.command {
            assert!(backup_args.force);
            assert!(matches!(backup_args.backup_type, BackupType::Data));
            assert!(backup_args.verify);
        } else {
            panic!("Expected Backup command");
        }
    }

    #[test]
    fn test_stats_args() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "stats",
            "--detailed",
            "--format", "json",
            "--nomi-id", "test123",
        ]).unwrap();

        if let Commands::Stats(stats_args) = args.command {
            assert!(stats_args.detailed);
            assert!(matches!(stats_args.format, OutputFormat::Json));
            assert_eq!(stats_args.nomi_id, Some("test123".to_string()));
        } else {
            panic!("Expected Stats command");
        }
    }

    #[test]
    fn test_export_args() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "export",
            "--output", "messages.json",
            "--format", "json",
            "--pretty",
        ]).unwrap();

        if let Commands::Export(export_args) = args.command {
            assert_eq!(export_args.output, PathBuf::from("messages.json"));
            assert!(matches!(export_args.format, ExportFormat::Json));
            assert!(export_args.pretty);
        } else {
            panic!("Expected Export command");
        }
    }

    #[test]
    fn test_validate_args() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "validate",
            "--database",
            "--api",
        ]).unwrap();

        if let Commands::Validate(validate_args) = args.command {
            assert!(validate_args.database);
            assert!(validate_args.api);
            assert!(!validate_args.google_drive);
        } else {
            panic!("Expected Validate command");
        }
    }

    #[test]
    fn test_global_options() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "--config", "custom.toml",
            "--database-url", "postgresql://test",
            "--dry-run",
            "sync",
        ]).unwrap();

        assert_eq!(args.config, Some(PathBuf::from("custom.toml")));
        assert_eq!(args.database_url, Some("postgresql://test".to_string()));
        assert!(args.dry_run);
    }

    #[test]
    fn test_conflicting_options() {
        let result = CliArgs::try_parse_from([
            "nomi-tools",
            "--verbose",
            "--quiet",
            "sync",
        ]);

        assert!(result.is_err());
    }

    #[test]
    fn test_datetime_parsing() {
        // Test ISO 8601 format
        let dt = parse_datetime("2023-12-01T10:30:00Z").unwrap();
        assert_eq!(dt.year(), 2023);
        assert_eq!(dt.month(), 12);
        assert_eq!(dt.day(), 1);

        // Test common date format
        let dt = parse_datetime("2023-12-01 10:30:00").unwrap();
        assert_eq!(dt.year(), 2023);
        assert_eq!(dt.month(), 12);
        assert_eq!(dt.day(), 1);

        // Test date only
        let dt = parse_datetime("2023-12-01").unwrap();
        assert_eq!(dt.year(), 2023);
        assert_eq!(dt.month(), 12);
        assert_eq!(dt.day(), 1);
        assert_eq!(dt.hour(), 0);

        // Test invalid format
        assert!(parse_datetime("invalid").is_err());
    }

    #[test]
    fn test_config_overrides() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "--verbose",
            "--database-url", "test-url",
            "--session-token", "test-token",
            "sync",
        ]).unwrap();

        let overrides = ConfigOverrides::from(&args);
        assert!(overrides.verbose);
        assert_eq!(overrides.database_url, Some("test-url".to_string()));
        assert_eq!(overrides.session_token, Some("test-token".to_string()));
    }

    #[test]
    fn test_validation_success() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "sync",
        ]).unwrap();

        assert!(args.validate().is_ok());
    }

    #[test]
    fn test_validation_date_range() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "export",
            "--output", "test.json",
            "--since", "2023-12-01",
            "--until", "2023-11-01", // before since
        ]).unwrap();

        assert!(args.validate().is_err());
    }

    #[test]
    fn test_backup_type_enum() {
        assert!(matches!(BackupType::Full, BackupType::Full));
        assert!(matches!(BackupType::Data, BackupType::Data));
        assert!(matches!(BackupType::Schema, BackupType::Schema));
    }

    #[test]
    fn test_output_format_enum() {
        assert!(matches!(OutputFormat::Table, OutputFormat::Table));
        assert!(matches!(OutputFormat::Json, OutputFormat::Json));
        assert!(matches!(OutputFormat::Csv, OutputFormat::Csv));
        assert!(matches!(OutputFormat::Yaml, OutputFormat::Yaml));
    }

    #[test]
    fn test_export_format_enum() {
        assert!(matches!(ExportFormat::Json, ExportFormat::Json));
        assert!(matches!(ExportFormat::Csv, ExportFormat::Csv));
        assert!(matches!(ExportFormat::Sql, ExportFormat::Sql));
    }

    #[test]
    fn test_cli_args_helpers() {
        let args = CliArgs::try_parse_from([
            "nomi-tools",
            "--verbose",
            "--config", "test.toml",
            "sync",
        ]).unwrap();

        assert!(args.is_verbose());
        assert!(!args.is_quiet());
        assert_eq!(args.get_config_path(), Some(&PathBuf::from("test.toml")));
    }
}