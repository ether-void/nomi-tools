// ABOUTME: Sensitive data redaction for logs to prevent credential and content leakage
// ABOUTME: Uses regex patterns to identify and replace sensitive information in log messages

use regex::Regex;
use serde::{Serialize, Deserialize};
use std::collections::HashMap;

/// Redacts sensitive data from log messages and structured data
#[derive(Debug, Clone)]
pub struct SensitiveDataRedactor {
    patterns: Vec<CompiledPattern>,
    field_patterns: HashMap<String, Regex>,
}

/// Compiled regex pattern with metadata
#[derive(Debug, Clone)]
struct CompiledPattern {
    regex: Regex,
    name: String,
    replacement: String,
}

/// Redaction result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedactionResult {
    pub original_length: usize,
    pub redacted_length: usize,
    pub redaction_count: usize,
    pub patterns_matched: Vec<String>,
}

impl SensitiveDataRedactor {
    /// Create new redactor with pattern list
    pub fn new(patterns: &[String]) -> Self {
        let mut compiled_patterns = Vec::new();
        let mut field_patterns = HashMap::new();
        
        for pattern in patterns {
            // Create field-based patterns (for JSON/structured logs)
            if let Ok(field_regex) = Regex::new(&format!(r#""{}"\s*:\s*"[^"]*""#, pattern)) {
                field_patterns.insert(
                    pattern.clone(),
                    field_regex,
                );
            }
            
            // Create content-based patterns
            let content_patterns = vec![
                // Token patterns
                (format!(r"{}[=:]\s*[A-Za-z0-9+/]{{20,}}", pattern), "***TOKEN***"),
                // Password patterns  
                (format!(r"{}[=:]\s*\S{{8,}}", pattern), "***PASSWORD***"),
                // Key patterns
                (format!(r"{}[=:]\s*[A-Za-z0-9]{{32,}}", pattern), "***KEY***"),
                // General sensitive field patterns
                (format!(r"{}[=:]\s*\S+", pattern), "***REDACTED***"),
            ];
            
            for (pattern_str, replacement) in content_patterns {
                if let Ok(regex) = Regex::new(&pattern_str) {
                    compiled_patterns.push(CompiledPattern {
                        regex,
                        name: pattern.clone(),
                        replacement: replacement.to_string(),
                    });
                }
            }
        }
        
        // Add default sensitive patterns
        Self::add_default_patterns(&mut compiled_patterns);
        
        Self {
            patterns: compiled_patterns,
            field_patterns,
        }
    }
    
    /// Add default patterns for common sensitive data
    fn add_default_patterns(patterns: &mut Vec<CompiledPattern>) {
        let default_patterns = vec![
            // Credit card numbers
            (r"\b\d{4}[-\s]?\d{4}[-\s]?\d{4}[-\s]?\d{4}\b", "***CARD***"),
            // Email addresses in sensitive contexts
            (r"password.*@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}", "***EMAIL***"),
            // URLs with credentials
            (r"https?://[^:]+:[^@]+@[^\s]+", "***URL_WITH_CREDS***"),
            // Database connection strings
            (r"postgres://[^:]+:[^@]+@[^\s]+", "***DB_CONNECTION***"),
            // JWT tokens
            (r"eyJ[A-Za-z0-9+/]*\.eyJ[A-Za-z0-9+/]*\.[A-Za-z0-9+/]*", "***JWT***"),
            // API keys (common formats)
            (r"[Aa][Pp][Ii][-_]?[Kk][Ee][Yy][=:\s]*[A-Za-z0-9]{20,}", "***API_KEY***"),
            // Session tokens
            (r"[Ss]ession[-_]?[Tt]oken[=:\s]*[A-Za-z0-9+/]{20,}", "***SESSION***"),
            // Bearer tokens
            (r"[Bb]earer\s+[A-Za-z0-9+/=]{20,}", "***BEARER***"),
        ];
        
        for (pattern_str, replacement) in default_patterns {
            if let Ok(regex) = Regex::new(pattern_str) {
                patterns.push(CompiledPattern {
                    regex,
                    name: "default_sensitive".to_string(),
                    replacement: replacement.to_string(),
                });
            }
        }
    }
    
    /// Redact sensitive data from text
    pub fn redact_text(&self, text: &str) -> (String, RedactionResult) {
        let original_length = text.len();
        let mut result = text.to_string();
        let mut redaction_count = 0;
        let mut patterns_matched = Vec::new();
        
        for pattern in &self.patterns {
            let before_len = result.len();
            result = pattern.regex.replace_all(&result, &pattern.replacement).to_string();
            let after_len = result.len();
            
            if before_len != after_len {
                redaction_count += 1;
                patterns_matched.push(pattern.name.clone());
            }
        }
        
        let redaction_result = RedactionResult {
            original_length,
            redacted_length: result.len(),
            redaction_count,
            patterns_matched,
        };
        
        (result, redaction_result)
    }
    
    /// Redact sensitive data from JSON string
    pub fn redact_json(&self, json: &str) -> (String, RedactionResult) {
        let original_length = json.len();
        let mut result = json.to_string();
        let mut redaction_count = 0;
        let mut patterns_matched = Vec::new();
        
        // Apply field-specific redactions
        for (field_name, regex) in &self.field_patterns {
            let before_len = result.len();
            result = regex.replace_all(&result, &format!(r#""{}"": "***REDACTED***""#, field_name)).to_string();
            let after_len = result.len();
            
            if before_len != after_len {
                redaction_count += 1;
                patterns_matched.push(field_name.clone());
            }
        }
        
        // Apply general text redactions
        let (text_result, text_redaction) = self.redact_text(&result);
        result = text_result;
        redaction_count += text_redaction.redaction_count;
        patterns_matched.extend(text_redaction.patterns_matched);
        
        let redaction_result = RedactionResult {
            original_length,
            redacted_length: result.len(),
            redaction_count,
            patterns_matched,
        };
        
        (result, redaction_result)
    }
    
    /// Redact structured data (serde_json::Value)
    pub fn redact_structured_data(&self, value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut new_map = serde_json::Map::new();
                for (key, val) in map {
                    if self.is_sensitive_field(key) {
                        new_map.insert(key.clone(), serde_json::Value::String("***REDACTED***".to_string()));
                    } else {
                        new_map.insert(key.clone(), self.redact_structured_data(val));
                    }
                }
                serde_json::Value::Object(new_map)
            }
            serde_json::Value::Array(arr) => {
                let new_arr: Vec<serde_json::Value> = arr
                    .iter()
                    .map(|v| self.redact_structured_data(v))
                    .collect();
                serde_json::Value::Array(new_arr)
            }
            serde_json::Value::String(s) => {
                let (redacted, _) = self.redact_text(s);
                serde_json::Value::String(redacted)
            }
            _ => value.clone(),
        }
    }
    
    /// Check if a field name indicates sensitive data
    fn is_sensitive_field(&self, field_name: &str) -> bool {
        let sensitive_fields = [
            "password", "token", "key", "secret", "credential", 
            "auth", "session", "csrf", "content", "message",
            "encryption_key", "session_token", "csrf_token",
            "api_key", "bearer", "authorization"
        ];
        
        let field_lower = field_name.to_lowercase();
        sensitive_fields.iter().any(|&sensitive| field_lower.contains(sensitive))
    }
    
    /// Get redaction statistics
    pub fn get_statistics(&self) -> RedactorStatistics {
        RedactorStatistics {
            pattern_count: self.patterns.len(),
            field_pattern_count: self.field_patterns.len(),
            patterns: self.patterns.iter().map(|p| p.name.clone()).collect(),
        }
    }
}

/// Redactor statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedactorStatistics {
    pub pattern_count: usize,
    pub field_pattern_count: usize,
    pub patterns: Vec<String>,
}

/// Default redactor instance for convenience
static DEFAULT_PATTERNS: &[&str] = &[
    "session_token",
    "csrf_token", 
    "password",
    "encryption_key",
    "content",
    "message",
    "api_key",
    "secret",
];

impl Default for SensitiveDataRedactor {
    fn default() -> Self {
        let patterns: Vec<String> = DEFAULT_PATTERNS.iter().map(|s| s.to_string()).collect();
        Self::new(&patterns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    
    #[test]
    fn test_redactor_creation() {
        let patterns = vec!["password".to_string(), "token".to_string()];
        let redactor = SensitiveDataRedactor::new(&patterns);
        
        assert!(!redactor.patterns.is_empty());
        assert!(!redactor.field_patterns.is_empty());
    }
    
    #[test]
    fn test_text_redaction() {
        let redactor = SensitiveDataRedactor::default();
        
        let sensitive_text = "The password=secret123 and session_token=abc123def456";
        let (redacted, result) = redactor.redact_text(sensitive_text);
        
        assert_ne!(redacted, sensitive_text);
        assert!(redacted.contains("***"));
        assert!(result.redaction_count > 0);
        assert!(!result.patterns_matched.is_empty());
    }
    
    #[test]
    fn test_json_redaction() {
        let redactor = SensitiveDataRedactor::default();
        
        let json_str = r#"{"session_token": "secret123", "username": "user", "content": "sensitive message"}"#;
        let (redacted, result) = redactor.redact_json(json_str);
        
        assert_ne!(redacted, json_str);
        assert!(redacted.contains("***REDACTED***"));
        assert!(result.redaction_count > 0);
    }
    
    #[test]
    fn test_structured_data_redaction() {
        let redactor = SensitiveDataRedactor::default();
        
        let data = json!({
            "session_token": "secret123",
            "username": "user",
            "content": "sensitive message",
            "metadata": {
                "password": "secret",
                "public_info": "safe"
            }
        });
        
        let redacted = redactor.redact_structured_data(&data);
        
        assert_eq!(redacted["session_token"], "***REDACTED***");
        assert_eq!(redacted["username"], "user");
        assert_eq!(redacted["content"], "***REDACTED***");
        assert_eq!(redacted["metadata"]["password"], "***REDACTED***");
        assert_eq!(redacted["metadata"]["public_info"], "safe");
    }
    
    #[test]
    fn test_sensitive_field_detection() {
        let redactor = SensitiveDataRedactor::default();
        
        assert!(redactor.is_sensitive_field("password"));
        assert!(redactor.is_sensitive_field("session_token"));
        assert!(redactor.is_sensitive_field("api_key"));
        assert!(redactor.is_sensitive_field("SECRET_VALUE"));
        
        assert!(!redactor.is_sensitive_field("username"));
        assert!(!redactor.is_sensitive_field("public_data"));
        assert!(!redactor.is_sensitive_field("timestamp"));
    }
    
    #[test]
    fn test_default_patterns() {
        let redactor = SensitiveDataRedactor::default();
        
        // Test credit card redaction
        let (redacted, _) = redactor.redact_text("Credit card: 4532-1234-5678-9012");
        assert!(redacted.contains("***CARD***"));
        
        // Test JWT token redaction
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        let (redacted, _) = redactor.redact_text(jwt);
        assert!(redacted.contains("***JWT***"));
        
        // Test database URL redaction
        let (redacted, _) = redactor.redact_text("postgres://user:pass@localhost/db");
        assert!(redacted.contains("***DB_CONNECTION***"));
    }
    
    #[test]
    fn test_redaction_result() {
        let redactor = SensitiveDataRedactor::default();
        
        let text = "password=secret123";
        let (_, result) = redactor.redact_text(text);
        
        assert_eq!(result.original_length, text.len());
        assert!(result.redacted_length <= result.original_length);
        assert!(result.redaction_count > 0);
        assert!(!result.patterns_matched.is_empty());
    }
    
    #[test]
    fn test_no_redaction_needed() {
        let redactor = SensitiveDataRedactor::default();
        
        let safe_text = "This is a safe message with no sensitive data";
        let (redacted, result) = redactor.redact_text(safe_text);
        
        assert_eq!(redacted, safe_text);
        assert_eq!(result.redaction_count, 0);
        assert!(result.patterns_matched.is_empty());
    }
    
    #[test]
    fn test_redactor_statistics() {
        let patterns = vec!["test1".to_string(), "test2".to_string()];
        let redactor = SensitiveDataRedactor::new(&patterns);
        
        let stats = redactor.get_statistics();
        
        assert!(stats.pattern_count > 0);
        assert!(stats.field_pattern_count > 0);
        assert!(!stats.patterns.is_empty());
    }
    
    #[test]
    fn test_custom_patterns() {
        let patterns = vec!["custom_field".to_string()];
        let redactor = SensitiveDataRedactor::new(&patterns);
        
        let (redacted, result) = redactor.redact_text("custom_field=sensitive_value");
        
        assert_ne!(redacted, "custom_field=sensitive_value");
        assert!(result.redaction_count > 0);
    }
}