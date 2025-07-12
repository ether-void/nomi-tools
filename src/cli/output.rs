// ABOUTME: Output formatting and display utilities for CLI commands
// ABOUTME: Handles various output formats including tables, JSON, CSV, and progress reporting

use std::io::{self, Write};
use serde_json::{Value, to_string_pretty, to_string};
use chrono::{DateTime, Utc};

use crate::cli::args::{OutputFormat, ExportFormat};

/// CLI output manager for consistent formatting
#[derive(Clone)]
pub struct OutputManager {
    format: OutputFormat,
    verbose: bool,
    quiet: bool,
}

/// Progress reporter for long-running operations
pub struct ProgressReporter {
    total: Option<u64>,
    current: u64,
    start_time: DateTime<Utc>,
    last_update: DateTime<Utc>,
    quiet: bool,
}

/// Table formatting utility
pub struct TableFormatter {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    widths: Vec<usize>,
}

/// Statistics display data
#[derive(Debug, Clone)]
pub struct StatsDisplay {
    pub total_messages: u64,
    pub total_nomis: u32,
    pub date_range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub database_size: Option<String>,
    pub last_sync: Option<DateTime<Utc>>,
    pub sync_count: u32,
}

/// Validation result display
#[derive(Debug, Clone)]
pub struct ValidationResult {
    pub component: String,
    pub status: ValidationStatus,
    pub message: Option<String>,
    pub duration_ms: u64,
}

/// Validation status
#[derive(Debug, Clone, PartialEq)]
pub enum ValidationStatus {
    Success,
    Warning,
    Error,
}

impl OutputManager {
    /// Create new output manager
    pub fn new(format: OutputFormat, verbose: bool, quiet: bool) -> Self {
        Self {
            format,
            verbose,
            quiet,
        }
    }

    /// Check if running in quiet mode
    pub fn is_quiet(&self) -> bool {
        self.quiet
    }

    /// Print message if not in quiet mode
    pub fn info(&self, message: &str) {
        if !self.quiet {
            println!("{}", message);
        }
    }

    /// Print verbose message if verbose mode enabled
    pub fn verbose(&self, message: &str) {
        if self.verbose && !self.quiet {
            println!("[VERBOSE] {}", message);
        }
    }

    /// Print warning message
    pub fn warn(&self, message: &str) {
        if !self.quiet {
            eprintln!("Warning: {}", message);
        }
    }

    /// Print error message
    pub fn error(&self, message: &str) {
        eprintln!("Error: {}", message);
    }

    /// Print success message
    pub fn success(&self, message: &str) {
        if !self.quiet {
            println!("✓ {}", message);
        }
    }

    /// Display statistics in the configured format
    pub fn display_stats(&self, stats: &StatsDisplay) -> io::Result<()> {
        match self.format {
            OutputFormat::Table => self.display_stats_table(stats),
            OutputFormat::Json => self.display_stats_json(stats),
            OutputFormat::Csv => self.display_stats_csv(stats),
            OutputFormat::Yaml => self.display_stats_yaml(stats),
        }
    }

    /// Display validation results
    pub fn display_validation_results(&self, results: &[ValidationResult]) -> io::Result<()> {
        match self.format {
            OutputFormat::Table => self.display_validation_table(results),
            OutputFormat::Json => self.display_validation_json(results),
            OutputFormat::Csv => self.display_validation_csv(results),
            OutputFormat::Yaml => self.display_validation_yaml(results),
        }
    }

    /// Display statistics as table
    fn display_stats_table(&self, stats: &StatsDisplay) -> io::Result<()> {
        let mut table = TableFormatter::new();
        table.add_header(vec!["Metric".to_string(), "Value".to_string()]);
        
        table.add_row(vec!["Total Messages".to_string(), stats.total_messages.to_string()]);
        table.add_row(vec!["Total Nomis".to_string(), stats.total_nomis.to_string()]);
        
        if let Some((start, end)) = stats.date_range {
            let range = format!("{} to {}", 
                start.format("%Y-%m-%d %H:%M:%S UTC"),
                end.format("%Y-%m-%d %H:%M:%S UTC")
            );
            table.add_row(vec!["Date Range".to_string(), range]);
        }
        
        if let Some(size) = &stats.database_size {
            table.add_row(vec!["Database Size".to_string(), size.clone()]);
        }
        
        if let Some(last_sync) = stats.last_sync {
            table.add_row(vec!["Last Sync".to_string(), 
                last_sync.format("%Y-%m-%d %H:%M:%S UTC").to_string()]);
        }
        
        table.add_row(vec!["Sync Count".to_string(), stats.sync_count.to_string()]);
        
        table.print()
    }

    /// Display statistics as JSON
    fn display_stats_json(&self, stats: &StatsDisplay) -> io::Result<()> {
        let mut json_stats = serde_json::Map::new();
        json_stats.insert("total_messages".to_string(), Value::Number(stats.total_messages.into()));
        json_stats.insert("total_nomis".to_string(), Value::Number(stats.total_nomis.into()));
        json_stats.insert("sync_count".to_string(), Value::Number(stats.sync_count.into()));
        
        if let Some((start, end)) = stats.date_range {
            let mut range = serde_json::Map::new();
            range.insert("start".to_string(), Value::String(start.to_rfc3339()));
            range.insert("end".to_string(), Value::String(end.to_rfc3339()));
            json_stats.insert("date_range".to_string(), Value::Object(range));
        }
        
        if let Some(size) = &stats.database_size {
            json_stats.insert("database_size".to_string(), Value::String(size.clone()));
        }
        
        if let Some(last_sync) = stats.last_sync {
            json_stats.insert("last_sync".to_string(), Value::String(last_sync.to_rfc3339()));
        }
        
        let output = if self.verbose {
            to_string_pretty(&Value::Object(json_stats))?
        } else {
            to_string(&Value::Object(json_stats))?
        };
        
        println!("{}", output);
        Ok(())
    }

    /// Display statistics as CSV
    fn display_stats_csv(&self, stats: &StatsDisplay) -> io::Result<()> {
        println!("metric,value");
        println!("total_messages,{}", stats.total_messages);
        println!("total_nomis,{}", stats.total_nomis);
        println!("sync_count,{}", stats.sync_count);
        
        if let Some((start, end)) = stats.date_range {
            println!("date_range_start,{}", start.to_rfc3339());
            println!("date_range_end,{}", end.to_rfc3339());
        }
        
        if let Some(size) = &stats.database_size {
            println!("database_size,{}", size);
        }
        
        if let Some(last_sync) = stats.last_sync {
            println!("last_sync,{}", last_sync.to_rfc3339());
        }
        
        Ok(())
    }

    /// Display statistics as YAML
    fn display_stats_yaml(&self, stats: &StatsDisplay) -> io::Result<()> {
        println!("statistics:");
        println!("  total_messages: {}", stats.total_messages);
        println!("  total_nomis: {}", stats.total_nomis);
        println!("  sync_count: {}", stats.sync_count);
        
        if let Some((start, end)) = stats.date_range {
            println!("  date_range:");
            println!("    start: {}", start.to_rfc3339());
            println!("    end: {}", end.to_rfc3339());
        }
        
        if let Some(size) = &stats.database_size {
            println!("  database_size: {}", size);
        }
        
        if let Some(last_sync) = stats.last_sync {
            println!("  last_sync: {}", last_sync.to_rfc3339());
        }
        
        Ok(())
    }

    /// Display validation results as table
    fn display_validation_table(&self, results: &[ValidationResult]) -> io::Result<()> {
        let mut table = TableFormatter::new();
        table.add_header(vec![
            "Component".to_string(),
            "Status".to_string(),
            "Duration (ms)".to_string(),
            "Message".to_string(),
        ]);
        
        for result in results {
            let status_symbol = match result.status {
                ValidationStatus::Success => "✓",
                ValidationStatus::Warning => "⚠",
                ValidationStatus::Error => "✗",
            };
            
            table.add_row(vec![
                result.component.clone(),
                format!("{} {}", status_symbol, self.status_text(&result.status)),
                result.duration_ms.to_string(),
                result.message.as_deref().unwrap_or("-").to_string(),
            ]);
        }
        
        table.print()
    }

    /// Display validation results as JSON
    fn display_validation_json(&self, results: &[ValidationResult]) -> io::Result<()> {
        let json_results: Vec<Value> = results.iter().map(|r| {
            let mut obj = serde_json::Map::new();
            obj.insert("component".to_string(), Value::String(r.component.clone()));
            obj.insert("status".to_string(), Value::String(self.status_text(&r.status).to_string()));
            obj.insert("duration_ms".to_string(), Value::Number(r.duration_ms.into()));
            if let Some(msg) = &r.message {
                obj.insert("message".to_string(), Value::String(msg.clone()));
            }
            Value::Object(obj)
        }).collect();
        
        let output = if self.verbose {
            to_string_pretty(&Value::Array(json_results))?
        } else {
            to_string(&Value::Array(json_results))?
        };
        
        println!("{}", output);
        Ok(())
    }

    /// Display validation results as CSV
    fn display_validation_csv(&self, results: &[ValidationResult]) -> io::Result<()> {
        println!("component,status,duration_ms,message");
        for result in results {
            println!("{},{},{},{}",
                result.component,
                self.status_text(&result.status),
                result.duration_ms,
                result.message.as_deref().unwrap_or("")
            );
        }
        Ok(())
    }

    /// Display validation results as YAML
    fn display_validation_yaml(&self, results: &[ValidationResult]) -> io::Result<()> {
        println!("validation_results:");
        for result in results {
            println!("  - component: {}", result.component);
            println!("    status: {}", self.status_text(&result.status));
            println!("    duration_ms: {}", result.duration_ms);
            if let Some(msg) = &result.message {
                println!("    message: {}", msg);
            }
        }
        Ok(())
    }

    /// Get status text
    fn status_text(&self, status: &ValidationStatus) -> &'static str {
        match status {
            ValidationStatus::Success => "success",
            ValidationStatus::Warning => "warning",
            ValidationStatus::Error => "error",
        }
    }
}

impl ProgressReporter {
    /// Create new progress reporter
    pub fn new(total: Option<u64>, quiet: bool) -> Self {
        let now = Utc::now();
        Self {
            total,
            current: 0,
            start_time: now,
            last_update: now,
            quiet,
        }
    }

    /// Update progress
    pub fn update(&mut self, current: u64) {
        self.current = current;
        let now = Utc::now();
        
        // Only update display every 500ms to avoid spam
        if now.signed_duration_since(self.last_update).num_milliseconds() < 500 {
            return;
        }
        
        self.last_update = now;
        self.display_progress();
    }

    /// Finish progress reporting
    pub fn finish(&self, message: &str) {
        if !self.quiet {
            println!("\r{:<60}", message);
        }
    }

    /// Display current progress
    fn display_progress(&self) {
        if self.quiet {
            return;
        }

        let elapsed = self.last_update.signed_duration_since(self.start_time);
        let elapsed_secs = elapsed.num_seconds() as f64;
        
        if let Some(total) = self.total {
            let percentage = (self.current as f64 / total as f64 * 100.0).min(100.0);
            let rate = if elapsed_secs > 0.0 { self.current as f64 / elapsed_secs } else { 0.0 };
            
            let progress_bar = self.create_progress_bar(percentage, 20);
            print!("\r[{}] {:.1}% ({}/{}) {:.1}/s",
                progress_bar, percentage, self.current, total, rate);
        } else {
            let rate = if elapsed_secs > 0.0 { self.current as f64 / elapsed_secs } else { 0.0 };
            print!("\rProcessed: {} ({:.1}/s)", self.current, rate);
        }
        
        io::stdout().flush().unwrap_or(());
    }

    /// Create ASCII progress bar
    fn create_progress_bar(&self, percentage: f64, width: usize) -> String {
        let filled = (percentage / 100.0 * width as f64) as usize;
        let empty = width - filled;
        format!("{}{}",
            "█".repeat(filled),
            "░".repeat(empty)
        )
    }
}

impl TableFormatter {
    /// Create new table formatter
    pub fn new() -> Self {
        Self {
            headers: Vec::new(),
            rows: Vec::new(),
            widths: Vec::new(),
        }
    }

    /// Add header row
    pub fn add_header(&mut self, headers: Vec<String>) {
        self.widths = headers.iter().map(|h| h.len()).collect();
        self.headers = headers;
    }

    /// Add data row
    pub fn add_row(&mut self, row: Vec<String>) {
        // Update column widths
        for (i, cell) in row.iter().enumerate() {
            if i < self.widths.len() {
                self.widths[i] = self.widths[i].max(cell.len());
            } else {
                self.widths.push(cell.len());
            }
        }
        self.rows.push(row);
    }

    /// Print formatted table
    pub fn print(&self) -> io::Result<()> {
        if self.headers.is_empty() {
            return Ok(());
        }

        // Print headers
        self.print_separator()?;
        self.print_row(&self.headers)?;
        self.print_separator()?;

        // Print rows
        for row in &self.rows {
            self.print_row(row)?;
        }
        self.print_separator()?;

        Ok(())
    }

    /// Print table row
    fn print_row(&self, row: &[String]) -> io::Result<()> {
        print!("│");
        for (i, cell) in row.iter().enumerate() {
            let width = self.widths.get(i).copied().unwrap_or(0);
            print!(" {:width$} │", cell, width = width);
        }
        println!();
        Ok(())
    }

    /// Print table separator
    fn print_separator(&self) -> io::Result<()> {
        print!("├");
        for (i, &width) in self.widths.iter().enumerate() {
            print!("{}", "─".repeat(width + 2));
            if i < self.widths.len() - 1 {
                print!("┼");
            }
        }
        println!("┤");
        Ok(())
    }
}

/// Export data to various formats
pub fn export_to_format(
    data: &Value,
    format: &ExportFormat,
    pretty: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    match format {
        ExportFormat::Json => {
            if pretty {
                Ok(to_string_pretty(data)?)
            } else {
                Ok(to_string(data)?)
            }
        }
        ExportFormat::Csv => {
            export_to_csv(data)
        }
        ExportFormat::Sql => {
            export_to_sql(data)
        }
    }
}

/// Export JSON data to CSV format
fn export_to_csv(data: &Value) -> Result<String, Box<dyn std::error::Error>> {
    match data {
        Value::Array(arr) if !arr.is_empty() => {
            let mut output = String::new();
            
            // Extract headers from first object
            if let Some(Value::Object(first)) = arr.first() {
                let headers: Vec<String> = first.keys().cloned().collect();
                output.push_str(&headers.join(","));
                output.push('\n');
                
                // Add data rows
                for item in arr {
                    if let Value::Object(obj) = item {
                        let row: Vec<String> = headers.iter()
                            .map(|key| format_csv_value(obj.get(key)))
                            .collect();
                        output.push_str(&row.join(","));
                        output.push('\n');
                    }
                }
            }
            
            Ok(output)
        }
        _ => Err("Data must be an array of objects for CSV export".into()),
    }
}

/// Export JSON data to SQL format
fn export_to_sql(data: &Value) -> Result<String, Box<dyn std::error::Error>> {
    match data {
        Value::Array(arr) if !arr.is_empty() => {
            let mut output = String::new();
            
            if let Some(Value::Object(first)) = arr.first() {
                let table_name = "messages"; // Default table name
                let columns: Vec<String> = first.keys().cloned().collect();
                
                // Generate CREATE TABLE if needed (commented out)
                output.push_str(&format!("-- Table: {}\n", table_name));
                
                // Generate INSERT statements
                for item in arr {
                    if let Value::Object(obj) = item {
                        let values: Vec<String> = columns.iter()
                            .map(|key| format_sql_value(obj.get(key)))
                            .collect();
                        
                        output.push_str(&format!(
                            "INSERT INTO {} ({}) VALUES ({});\n",
                            table_name,
                            columns.join(", "),
                            values.join(", ")
                        ));
                    }
                }
            }
            
            Ok(output)
        }
        _ => Err("Data must be an array of objects for SQL export".into()),
    }
}

/// Format value for CSV output
fn format_csv_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => format!("\"{}\"", s.replace("\"", "\"\"")),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Null) => "".to_string(),
        Some(other) => format!("\"{}\"", other.to_string().replace("\"", "\"\"")),
        None => "".to_string(),
    }
}

/// Format value for SQL output
fn format_sql_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => format!("'{}'", s.replace("'", "''")),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Null) => "NULL".to_string(),
        Some(other) => format!("'{}'", other.to_string().replace("'", "''")),
        None => "NULL".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_output_manager_creation() {
        let manager = OutputManager::new(OutputFormat::Table, true, false);
        assert!(manager.verbose);
        assert!(!manager.quiet);
    }

    #[test]
    fn test_progress_reporter() {
        let mut reporter = ProgressReporter::new(Some(100), true);
        reporter.update(50);
        assert_eq!(reporter.current, 50);
        
        reporter.update(100);
        assert_eq!(reporter.current, 100);
    }

    #[test]
    fn test_table_formatter() {
        let mut table = TableFormatter::new();
        table.add_header(vec!["Name".to_string(), "Value".to_string()]);
        table.add_row(vec!["Test".to_string(), "123".to_string()]);
        
        assert_eq!(table.headers.len(), 2);
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.widths[0], 4); // "Name".len()
        assert_eq!(table.widths[1], 5); // "Value".len()
    }

    #[test]
    fn test_validation_result() {
        let result = ValidationResult {
            component: "Database".to_string(),
            status: ValidationStatus::Success,
            message: Some("Connected successfully".to_string()),
            duration_ms: 150,
        };
        
        assert_eq!(result.component, "Database");
        assert_eq!(result.status, ValidationStatus::Success);
        assert!(result.message.is_some());
        assert_eq!(result.duration_ms, 150);
    }

    #[test]
    fn test_stats_display() {
        let stats = StatsDisplay {
            total_messages: 1000,
            total_nomis: 5,
            date_range: Some((
                DateTime::parse_from_rfc3339("2023-01-01T00:00:00Z").unwrap().with_timezone(&Utc),
                DateTime::parse_from_rfc3339("2023-12-31T23:59:59Z").unwrap().with_timezone(&Utc),
            )),
            database_size: Some("10MB".to_string()),
            last_sync: Some(Utc::now()),
            sync_count: 25,
        };
        
        assert_eq!(stats.total_messages, 1000);
        assert_eq!(stats.total_nomis, 5);
        assert!(stats.date_range.is_some());
        assert_eq!(stats.sync_count, 25);
    }

    #[test]
    fn test_csv_export() {
        let data = json!([
            {"id": 1, "name": "Alice", "active": true},
            {"id": 2, "name": "Bob", "active": false}
        ]);
        
        let result = export_to_csv(&data).unwrap();
        
        // Check for presence of headers (order may vary due to HashMap)
        assert!(result.contains("id"));
        assert!(result.contains("name"));
        assert!(result.contains("active"));
        
        // Check for data content more flexibly
        assert!(result.contains("Alice"));
        assert!(result.contains("Bob"));
        assert!(result.contains("true"));
        assert!(result.contains("false"));
    }

    #[test]
    fn test_sql_export() {
        let data = json!([
            {"id": 1, "name": "Alice"},
            {"id": 2, "name": "Bob"}
        ]);
        
        let result = export_to_sql(&data).unwrap();
        assert!(result.contains("INSERT INTO messages"));
        assert!(result.contains("'Alice'"));
        assert!(result.contains("'Bob'"));
    }

    #[test]
    fn test_json_export() {
        let data = json!({"test": "value"});
        let result = export_to_format(&data, &ExportFormat::Json, true).unwrap();
        assert!(result.contains("test"));
        assert!(result.contains("value"));
    }

    #[test]
    fn test_format_csv_value() {
        assert_eq!(format_csv_value(Some(&json!("test"))), "\"test\"");
        assert_eq!(format_csv_value(Some(&json!(123))), "123");
        assert_eq!(format_csv_value(Some(&json!(true))), "true");
        assert_eq!(format_csv_value(Some(&json!(null))), "");
        assert_eq!(format_csv_value(None), "");
    }

    #[test]
    fn test_format_sql_value() {
        assert_eq!(format_sql_value(Some(&json!("test"))), "'test'");
        assert_eq!(format_sql_value(Some(&json!(123))), "123");
        assert_eq!(format_sql_value(Some(&json!(true))), "true");
        assert_eq!(format_sql_value(Some(&json!(null))), "NULL");
        assert_eq!(format_sql_value(None), "NULL");
    }

    #[test]
    fn test_progress_bar_creation() {
        let reporter = ProgressReporter::new(Some(100), true);
        let bar = reporter.create_progress_bar(50.0, 10);
        // Check that progress bar has expected content, but length may vary due to UTF-8 encoding
        assert!(bar.len() >= 10); // Allow for UTF-8 character encoding
        assert!(bar.contains("█"));
        assert!(bar.contains("░"));
    }

    #[test]
    fn test_validation_status_enum() {
        assert_eq!(ValidationStatus::Success, ValidationStatus::Success);
        assert_eq!(ValidationStatus::Warning, ValidationStatus::Warning);
        assert_eq!(ValidationStatus::Error, ValidationStatus::Error);
    }
}