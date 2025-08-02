// ABOUTME: Data models for Nomi.ai messages with serialization and validation
// ABOUTME: Defines Message struct, error types, and validation logic

use std::collections::HashMap;
use serde::{Deserialize, Serialize, Deserializer};
use chrono::{DateTime, Utc};
use crate::database::{EncryptionManager, EncryptedField};

/// Custom error type for the application
#[derive(Debug, thiserror::Error)]
pub enum NomiError {
    #[error("Missing required field: {field}")]
    #[allow(dead_code)]
    MissingField { field: String },
    
    #[error("Invalid timestamp format: {value}")]
    #[allow(dead_code)]
    InvalidTimestamp { value: String },
    
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    
    #[error("Timestamp parsing error: {0}")]
    ChronoParse(#[from] chrono::ParseError),
    
    #[error("Encryption error: {0}")]
    Encryption(String),
    
    #[error("Network error: {message}")]
    NetworkError { message: String },
    
    #[error("Connection error: {message}")]
    #[allow(dead_code)]
    ConnectionError { message: String },
    
    #[error("Authentication error: {message}")]
    AuthenticationError { message: String },
    
    #[error("API error: {message}")]
    ApiError { message: String, code: Option<u32> },
    
    #[error("Rate limit exceeded")]
    RateLimitExceeded { retry_after: Option<u64> },
    
    #[error("Parse error: {message}")]
    ParseError { message: String },
    
    #[error("HTTP client error: {0}")]
    HttpClient(#[from] anyhow::Error),
}

/// Custom deserializer for ID fields that can be either string or integer
fn deserialize_id<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i.to_string())
            } else if let Some(f) = n.as_f64() {
                Ok(f.to_string())
            } else {
                Err(Error::custom("Invalid number format for ID"))
            }
        }
        _ => Err(Error::custom("ID must be a string or number")),
    }
}

/// Default timestamp function for missing sent fields
fn default_timestamp() -> DateTime<Utc> {
    Utc::now()
}

/// Represents a message from Nomi.ai
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    #[serde(rename = "uuid")]
    #[serde(deserialize_with = "deserialize_id")]
    pub id: String,
    pub nomi_id: String,
    #[serde(rename = "text")]
    pub content: Option<String>,
    #[serde(rename = "created")]
    #[serde(default = "default_timestamp")]
    pub timestamp: DateTime<Utc>,
    #[serde(rename = "type")]
    pub sender: String,
    
    // Capture all remaining fields into metadata using flatten
    #[serde(flatten)]
    pub metadata: HashMap<String, serde_json::Value>,
}

impl Message {
    /// Create a new Message with validation
    pub fn new(
        id: String,
        nomi_id: String,
        content: Option<String>,
        timestamp: DateTime<Utc>,
        sender: String,
        metadata: Option<HashMap<String, serde_json::Value>>,
    ) -> Result<Self, NomiError> {
        if id.trim().is_empty() {
            return Err(NomiError::MissingField { field: "id".to_string() });
        }
        
        if nomi_id.trim().is_empty() {
            return Err(NomiError::MissingField { field: "nomi_id".to_string() });
        }
        
        if sender.trim().is_empty() {
            return Err(NomiError::MissingField { field: "sender".to_string() });
        }

        Ok(Message {
            id,
            nomi_id,
            content,
            timestamp,
            sender,
            metadata: metadata.unwrap_or_default(),
        })
    }
    
    /// Parse timestamp from ISO string
    pub fn parse_timestamp(timestamp_str: &str) -> Result<DateTime<Utc>, NomiError> {
        timestamp_str.parse::<DateTime<Utc>>()
            .map_err(|e| NomiError::ChronoParse(e))
    }

    /// Create encrypted version for database storage
    pub fn to_encrypted(&self, encryption_manager: &EncryptionManager) -> Result<EncryptedMessage, NomiError> {
        let encrypted_content = if let Some(content) = &self.content {
            Some(encryption_manager.encrypt(content)
                .map_err(|e| NomiError::Encryption(e.to_string()))?)
        } else {
            None
        };

        let encrypted_metadata = encryption_manager.encrypt_metadata(&self.metadata)
            .map_err(|e| NomiError::Encryption(e.to_string()))?;

        Ok(EncryptedMessage {
            id: self.id.clone(),
            nomi_id: self.nomi_id.clone(),
            encrypted_content,
            timestamp: self.timestamp,
            sender: self.sender.clone(),
            encrypted_metadata,
        })
    }

    /// Create from encrypted version (decrypt from database)
    pub fn from_encrypted(encrypted: &EncryptedMessage, encryption_manager: &EncryptionManager) -> Result<Self, NomiError> {
        let content = if let Some(encrypted_content) = &encrypted.encrypted_content {
            Some(encryption_manager.decrypt(encrypted_content)
                .map_err(|e| NomiError::Encryption(e.to_string()))?)
        } else {
            None
        };

        let metadata = encryption_manager.decrypt_metadata(&encrypted.encrypted_metadata)
            .map_err(|e| NomiError::Encryption(e.to_string()))?;

        Ok(Message {
            id: encrypted.id.clone(),
            nomi_id: encrypted.nomi_id.clone(),
            content,
            timestamp: encrypted.timestamp,
            sender: encrypted.sender.clone(),
            metadata,
        })
    }
}

/// Encrypted version of Message for database storage
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedMessage {
    pub id: String,
    pub nomi_id: String,
    pub encrypted_content: Option<EncryptedField>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub timestamp: DateTime<Utc>,
    pub sender: String,
    pub encrypted_metadata: HashMap<String, serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    
    #[test]
    fn test_message_creation_success() {
        let timestamp = chrono::Utc::now();
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Hello world".to_string()),
            timestamp,
            "user".to_string(),
            None,
        );
        
        assert!(message.is_ok());
        let msg = message.unwrap();
        assert_eq!(msg.id, "msg123");
        assert_eq!(msg.nomi_id, "nomi456");
        assert_eq!(msg.content, Some("Hello world".to_string()));
        assert_eq!(msg.sender, "user");
        assert!(msg.metadata.is_empty());
    }
    
    #[test]
    fn test_message_creation_with_metadata() {
        let timestamp = chrono::Utc::now();
        let mut metadata = HashMap::new();
        metadata.insert("type".to_string(), json!("text"));
        metadata.insert("priority".to_string(), json!(1));
        
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Hello world".to_string()),
            timestamp,
            "user".to_string(),
            Some(metadata.clone()),
        );
        
        assert!(message.is_ok());
        let msg = message.unwrap();
        assert_eq!(msg.metadata, metadata);
    }
    
    #[test]
    fn test_message_creation_missing_id() {
        let timestamp = chrono::Utc::now();
        let message = Message::new(
            "".to_string(),  // Empty ID
            "nomi456".to_string(),
            Some("Hello world".to_string()),
            timestamp,
            "user".to_string(),
            None,
        );
        
        assert!(message.is_err());
        match message.unwrap_err() {
            NomiError::MissingField { field } => assert_eq!(field, "id"),
            _ => panic!("Expected MissingField error for id"),
        }
    }
    
    #[test]
    fn test_message_creation_missing_nomi_id() {
        let timestamp = chrono::Utc::now();
        let message = Message::new(
            "msg123".to_string(),
            "   ".to_string(),  // Whitespace only
            Some("Hello world".to_string()),
            timestamp,
            "user".to_string(),
            None,
        );
        
        assert!(message.is_err());
        match message.unwrap_err() {
            NomiError::MissingField { field } => assert_eq!(field, "nomi_id"),
            _ => panic!("Expected MissingField error for nomi_id"),
        }
    }
    
    #[test]
    fn test_message_creation_missing_sender() {
        let timestamp = chrono::Utc::now();
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Hello world".to_string()),
            timestamp,
            "".to_string(),  // Empty sender
            None,
        );
        
        assert!(message.is_err());
        match message.unwrap_err() {
            NomiError::MissingField { field } => assert_eq!(field, "sender"),
            _ => panic!("Expected MissingField error for sender"),
        }
    }
    
    #[test]
    fn test_message_json_serialization() {
        let timestamp = DateTime::parse_from_rfc3339("2023-01-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut metadata = HashMap::new();
        metadata.insert("type".to_string(), json!("text"));
        
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Hello world".to_string()),
            timestamp,
            "user".to_string(),
            Some(metadata),
        ).unwrap();
        
        let json_str = serde_json::to_string(&message).unwrap();
        assert!(json_str.contains("\"uuid\":\"msg123\""));
        assert!(json_str.contains("\"nomi_id\":\"nomi456\""));
        assert!(json_str.contains("\"text\":\"Hello world\""));
        assert!(json_str.contains("\"type\":\"user\""));
        assert!(json_str.contains("\"created\":\"")); // ISO timestamp
    }
    
    #[test]
    fn test_message_json_deserialization() {
        let json_str = r#"{
            "uuid": "msg123",
            "nomi_id": "nomi456",
            "text": "Hello world",
            "created": "2023-01-01T12:00:00Z",
            "type": "user",
            "message_type": "text"
        }"#;
        
        let message: Message = serde_json::from_str(json_str).unwrap();
        assert_eq!(message.id, "msg123");
        assert_eq!(message.nomi_id, "nomi456");
        assert_eq!(message.content, Some("Hello world".to_string()));
        assert_eq!(message.sender, "user");
        assert_eq!(message.metadata.get("message_type"), Some(&json!("text")));
    }
    
    #[test]
    fn test_message_json_deserialization_missing_optional_fields() {
        let json_str = r#"{
            "uuid": "msg123",
            "nomi_id": "nomi456",
            "text": null,
            "type": "user"
        }"#;
        
        let message: Message = serde_json::from_str(json_str).unwrap();
        assert_eq!(message.id, "msg123");
        assert_eq!(message.content, None);
        assert!(message.metadata.is_empty());
    }
    
    #[test]
    fn test_timestamp_parsing_valid_iso() {
        let timestamp_str = "2023-01-01T12:00:00Z";
        let parsed = Message::parse_timestamp(timestamp_str);
        assert!(parsed.is_ok());
        
        let expected = DateTime::parse_from_rfc3339(timestamp_str)
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(parsed.unwrap(), expected);
    }
    
    #[test]
    fn test_timestamp_parsing_invalid_format() {
        let timestamp_str = "invalid-timestamp";
        let parsed = Message::parse_timestamp(timestamp_str);
        assert!(parsed.is_err());
        
        match parsed.unwrap_err() {
            NomiError::ChronoParse(_) => (),
            _ => panic!("Expected ChronoParse error"),
        }
    }
    
    #[test]
    fn test_message_content_can_be_none() {
        let timestamp = chrono::Utc::now();
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            None,  // No content
            timestamp,
            "user".to_string(),
            None,
        );
        
        assert!(message.is_ok());
        let msg = message.unwrap();
        assert_eq!(msg.content, None);
    }

    #[test]
    fn test_message_encryption_basic() {
        let encryption_manager = EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap();
        let timestamp = chrono::Utc::now();
        
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Secret message content".to_string()),
            timestamp,
            "user".to_string(),
            None,
        ).unwrap();

        let encrypted = message.to_encrypted(&encryption_manager).unwrap();
        
        // Basic structure should be preserved
        assert_eq!(encrypted.id, "msg123");
        assert_eq!(encrypted.nomi_id, "nomi456");
        assert_eq!(encrypted.sender, "user");
        assert_eq!(encrypted.timestamp, timestamp);
        
        // Content should be encrypted
        assert!(encrypted.encrypted_content.is_some());
        let encrypted_content = encrypted.encrypted_content.as_ref().unwrap();
        assert!(!encrypted_content.data.is_empty());
        assert_ne!(encrypted_content.data, "Secret message content");
    }

    #[test]
    fn test_message_encryption_roundtrip() {
        let encryption_manager = EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap();
        let timestamp = chrono::Utc::now();
        let mut metadata = HashMap::new();
        metadata.insert("type".to_string(), json!("text"));
        metadata.insert("personal_info".to_string(), json!({"name": "John"}));
        
        let original_message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Secret message content".to_string()),
            timestamp,
            "user".to_string(),
            Some(metadata),
        ).unwrap();

        // Encrypt then decrypt
        let encrypted = original_message.to_encrypted(&encryption_manager).unwrap();
        let decrypted = Message::from_encrypted(&encrypted, &encryption_manager).unwrap();
        
        // Should match original
        assert_eq!(decrypted.id, original_message.id);
        assert_eq!(decrypted.nomi_id, original_message.nomi_id);
        assert_eq!(decrypted.content, original_message.content);
        assert_eq!(decrypted.timestamp, original_message.timestamp);
        assert_eq!(decrypted.sender, original_message.sender);
        assert_eq!(decrypted.metadata, original_message.metadata);
    }

    #[test]
    fn test_message_encryption_with_none_content() {
        let encryption_manager = EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap();
        let timestamp = chrono::Utc::now();
        
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            None,  // No content
            timestamp,
            "user".to_string(),
            None,
        ).unwrap();

        let encrypted = message.to_encrypted(&encryption_manager).unwrap();
        assert!(encrypted.encrypted_content.is_none());
        
        let decrypted = Message::from_encrypted(&encrypted, &encryption_manager).unwrap();
        assert_eq!(decrypted.content, None);
    }

    #[test]
    fn test_message_encryption_preserves_plaintext_fields() {
        let encryption_manager = EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap();
        let timestamp = chrono::Utc::now();
        let mut metadata = HashMap::new();
        metadata.insert("public_field".to_string(), json!("not secret"));
        metadata.insert("personal_info".to_string(), json!("sensitive"));
        
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Secret content".to_string()),
            timestamp,
            "user".to_string(),
            Some(metadata),
        ).unwrap();

        let encrypted = message.to_encrypted(&encryption_manager).unwrap();
        
        // Non-sensitive metadata should remain in plaintext for indexing
        assert_eq!(
            encrypted.encrypted_metadata.get("public_field"),
            Some(&json!("not secret"))
        );
        
        // Sensitive metadata should be encrypted
        assert!(encrypted.encrypted_metadata.contains_key("encrypted_personal_info"));
        assert!(!encrypted.encrypted_metadata.contains_key("personal_info"));
    }

    #[test]
    fn test_message_encryption_cannot_decrypt_with_wrong_key() {
        let encryption_manager1 = EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap();
        let encryption_manager2 = EncryptionManager::new("different_encryption_key_32_bytes_long").unwrap();
        let timestamp = chrono::Utc::now();
        
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Secret message".to_string()),
            timestamp,
            "user".to_string(),
            None,
        ).unwrap();

        let encrypted = message.to_encrypted(&encryption_manager1).unwrap();
        let decryption_result = Message::from_encrypted(&encrypted, &encryption_manager2);
        
        assert!(decryption_result.is_err());
    }

    #[test]
    fn test_encrypted_message_serialization() {
        let encryption_manager = EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap();
        let timestamp = DateTime::parse_from_rfc3339("2023-01-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        
        let message = Message::new(
            "msg123".to_string(),
            "nomi456".to_string(),
            Some("Test content".to_string()),
            timestamp,
            "user".to_string(),
            None,
        ).unwrap();

        let encrypted = message.to_encrypted(&encryption_manager).unwrap();
        
        // Should be able to serialize/deserialize EncryptedMessage
        let serialized = serde_json::to_string(&encrypted).unwrap();
        let deserialized: EncryptedMessage = serde_json::from_str(&serialized).unwrap();
        
        assert_eq!(deserialized.id, encrypted.id);
        assert_eq!(deserialized.nomi_id, encrypted.nomi_id);
        assert_eq!(deserialized.sender, encrypted.sender);
        assert_eq!(deserialized.timestamp, encrypted.timestamp);
    }
}