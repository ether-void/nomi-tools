// ABOUTME: AES-256-GCM encryption for sensitive message content and metadata
// ABOUTME: Provides field-level encryption with authenticated encryption and secure key handling

use aes_gcm::{
    aead::{Aead, AeadCore, KeyInit, OsRng},
    Aes256Gcm, Nonce, Key,
};
use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose};
use std::collections::HashMap;

/// Manages encryption and decryption of sensitive message data
#[derive(Clone)]
pub struct EncryptionManager {
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for EncryptionManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptionManager")
            .field("cipher", &"<AES-256-GCM cipher>")
            .finish()
    }
}

/// Encrypted field container with nonce
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EncryptedField {
    pub data: String,  // base64 encoded encrypted data + nonce
}

impl EncryptionManager {
    /// Create new encryption manager from configuration key
    pub fn new(encryption_key: &str) -> Result<Self> {
        if encryption_key.len() < 32 {
            return Err(anyhow::anyhow!(
                "Encryption key must be at least 32 characters long"
            ));
        }

        // Derive a proper 32-byte key from the configuration key
        let key = Self::derive_key(encryption_key)?;
        let cipher = Aes256Gcm::new(&key);

        Ok(Self { cipher })
    }

    /// Encrypt plaintext string to EncryptedField
    pub fn encrypt(&self, plaintext: &str) -> Result<EncryptedField> {
        if plaintext.is_empty() {
            return Ok(EncryptedField {
                data: String::new(),
            });
        }

        // Generate random nonce
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        
        // Encrypt the data
        let ciphertext = self.cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|_| anyhow::anyhow!("Failed to encrypt data"))?;

        // Combine nonce + ciphertext and encode as base64
        let mut combined = nonce.to_vec();
        combined.extend_from_slice(&ciphertext);
        let encoded = general_purpose::STANDARD.encode(&combined);

        Ok(EncryptedField { data: encoded })
    }

    /// Decrypt EncryptedField to plaintext string
    pub fn decrypt(&self, encrypted: &EncryptedField) -> Result<String> {
        if encrypted.data.is_empty() {
            return Ok(String::new());
        }

        // Decode from base64
        let combined = general_purpose::STANDARD
            .decode(&encrypted.data)
            .context("Failed to decode base64 encrypted data")?;

        if combined.len() < 12 {
            return Err(anyhow::anyhow!("Invalid encrypted data: too short"));
        }

        // Split nonce and ciphertext
        let (nonce_bytes, ciphertext) = combined.split_at(12);
        let nonce = Nonce::from_slice(nonce_bytes);

        // Decrypt the data
        let plaintext_bytes = self.cipher
            .decrypt(nonce, ciphertext)
            .map_err(|_| anyhow::anyhow!("Failed to decrypt data"))?;

        String::from_utf8(plaintext_bytes)
            .context("Decrypted data is not valid UTF-8")
    }

    /// Encrypt sensitive metadata fields
    pub fn encrypt_metadata(&self, metadata: &HashMap<String, serde_json::Value>) -> Result<HashMap<String, serde_json::Value>> {
        let mut encrypted_metadata = HashMap::new();
        
        for (key, value) in metadata {
            if Self::is_sensitive_metadata_field(key) {
                let plaintext = serde_json::to_string(value)
                    .context("Failed to serialize metadata value")?;
                let encrypted = self.encrypt(&plaintext)?;
                encrypted_metadata.insert(
                    format!("encrypted_{}", key),
                    serde_json::Value::String(encrypted.data)
                );
            } else {
                encrypted_metadata.insert(key.clone(), value.clone());
            }
        }
        
        Ok(encrypted_metadata)
    }

    /// Decrypt sensitive metadata fields
    pub fn decrypt_metadata(&self, metadata: &HashMap<String, serde_json::Value>) -> Result<HashMap<String, serde_json::Value>> {
        let mut decrypted_metadata = HashMap::new();
        
        for (key, value) in metadata {
            if key.starts_with("encrypted_") {
                let original_key = key.strip_prefix("encrypted_").unwrap();
                if let Some(encrypted_str) = value.as_str() {
                    let encrypted_field = EncryptedField { data: encrypted_str.to_string() };
                    let decrypted_str = self.decrypt(&encrypted_field)?;
                    let decrypted_value: serde_json::Value = serde_json::from_str(&decrypted_str)
                        .context("Failed to deserialize decrypted metadata")?;
                    decrypted_metadata.insert(original_key.to_string(), decrypted_value);
                }
            } else {
                decrypted_metadata.insert(key.clone(), value.clone());
            }
        }
        
        Ok(decrypted_metadata)
    }

    /// Derive a proper AES-256 key from configuration string
    fn derive_key(encryption_key: &str) -> Result<Key<Aes256Gcm>> {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        // Use a simple but deterministic key derivation
        // In production, consider using PBKDF2, scrypt, or Argon2
        let mut hasher = DefaultHasher::new();
        encryption_key.hash(&mut hasher);
        let hash1 = hasher.finish();

        encryption_key.hash(&mut hasher);
        let hash2 = hasher.finish();

        encryption_key.hash(&mut hasher);
        let hash3 = hasher.finish();

        encryption_key.hash(&mut hasher);
        let hash4 = hasher.finish();

        let mut key_bytes = [0u8; 32];
        key_bytes[0..8].copy_from_slice(&hash1.to_le_bytes());
        key_bytes[8..16].copy_from_slice(&hash2.to_le_bytes());
        key_bytes[16..24].copy_from_slice(&hash3.to_le_bytes());
        key_bytes[24..32].copy_from_slice(&hash4.to_le_bytes());

        Ok(*Key::<Aes256Gcm>::from_slice(&key_bytes))
    }

    /// Check if a metadata field should be encrypted
    fn is_sensitive_metadata_field(field_name: &str) -> bool {
        matches!(field_name, "personal_info" | "private_data" | "secrets" | "auth_data")
    }
}

impl EncryptedField {
    /// Create new empty encrypted field
    pub fn empty() -> Self {
        Self {
            data: String::new(),
        }
    }

    /// Check if field is empty
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn create_test_encryption_manager() -> EncryptionManager {
        EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap()
    }

    #[test]
    fn test_encryption_manager_creation() {
        let manager = create_test_encryption_manager();
        assert!(std::mem::size_of_val(&manager.cipher) > 0);
    }

    #[test]
    fn test_encryption_manager_short_key() {
        let result = EncryptionManager::new("short");
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("at least 32 characters"));
    }

    #[test]
    fn test_encrypt_decrypt_basic() {
        let manager = create_test_encryption_manager();
        let plaintext = "Hello, World!";

        let encrypted = manager.encrypt(plaintext).unwrap();
        assert!(!encrypted.data.is_empty());
        assert_ne!(encrypted.data, plaintext);

        let decrypted = manager.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_encrypt_decrypt_empty_string() {
        let manager = create_test_encryption_manager();
        let plaintext = "";

        let encrypted = manager.encrypt(plaintext).unwrap();
        assert!(encrypted.data.is_empty());

        let decrypted = manager.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_encrypt_decrypt_unicode() {
        let manager = create_test_encryption_manager();
        let plaintext = "Hello, 世界! 🌍";

        let encrypted = manager.encrypt(plaintext).unwrap();
        let decrypted = manager.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_encrypt_decrypt_long_text() {
        let manager = create_test_encryption_manager();
        let plaintext = "A".repeat(1000);

        let encrypted = manager.encrypt(&plaintext).unwrap();
        let decrypted = manager.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_encrypted_data_is_base64() {
        let manager = create_test_encryption_manager();
        let plaintext = "Test message";

        let encrypted = manager.encrypt(plaintext).unwrap();
        
        // Should be valid base64
        assert!(general_purpose::STANDARD.decode(&encrypted.data).is_ok());
    }

    #[test]
    fn test_different_nonces_produce_different_ciphertext() {
        let manager = create_test_encryption_manager();
        let plaintext = "Same message";

        let encrypted1 = manager.encrypt(plaintext).unwrap();
        let encrypted2 = manager.encrypt(plaintext).unwrap();

        // Different nonces should produce different ciphertext
        assert_ne!(encrypted1.data, encrypted2.data);

        // But both should decrypt to same plaintext
        assert_eq!(manager.decrypt(&encrypted1).unwrap(), plaintext);
        assert_eq!(manager.decrypt(&encrypted2).unwrap(), plaintext);
    }

    #[test]
    fn test_cannot_decrypt_with_wrong_key() {
        let manager1 = EncryptionManager::new("test_encryption_key_32_bytes_long_secure").unwrap();
        let manager2 = EncryptionManager::new("different_encryption_key_32_bytes_long").unwrap();

        let plaintext = "Secret message";
        let encrypted = manager1.encrypt(plaintext).unwrap();

        // Should fail to decrypt with wrong key
        let result = manager2.decrypt(&encrypted);
        assert!(result.is_err());
    }

    #[test]
    fn test_decrypt_invalid_data() {
        let manager = create_test_encryption_manager();

        // Test with invalid base64
        let invalid_encrypted = EncryptedField {
            data: "invalid base64!".to_string(),
        };
        assert!(manager.decrypt(&invalid_encrypted).is_err());

        // Test with too short data
        let short_encrypted = EncryptedField {
            data: general_purpose::STANDARD.encode(b"short"),
        };
        assert!(manager.decrypt(&short_encrypted).is_err());
    }

    #[test]
    fn test_encrypt_sensitive_metadata() {
        let manager = create_test_encryption_manager();
        let mut metadata = HashMap::new();
        metadata.insert("public_field".to_string(), json!("not secret"));
        metadata.insert("personal_info".to_string(), json!("sensitive data"));
        metadata.insert("normal_field".to_string(), json!(42));

        let encrypted_metadata = manager.encrypt_metadata(&metadata).unwrap();

        // Public fields should remain unchanged
        assert_eq!(encrypted_metadata.get("public_field"), Some(&json!("not secret")));
        assert_eq!(encrypted_metadata.get("normal_field"), Some(&json!(42)));

        // Sensitive field should be encrypted and prefixed
        assert!(encrypted_metadata.contains_key("encrypted_personal_info"));
        assert!(!encrypted_metadata.contains_key("personal_info"));
        
        let encrypted_value = encrypted_metadata.get("encrypted_personal_info").unwrap();
        assert!(encrypted_value.is_string());
        assert_ne!(encrypted_value.as_str().unwrap(), "sensitive data");
    }

    #[test]
    fn test_decrypt_sensitive_metadata() {
        let manager = create_test_encryption_manager();
        let mut metadata = HashMap::new();
        metadata.insert("public_field".to_string(), json!("not secret"));
        metadata.insert("personal_info".to_string(), json!("sensitive data"));

        let encrypted_metadata = manager.encrypt_metadata(&metadata).unwrap();
        let decrypted_metadata = manager.decrypt_metadata(&encrypted_metadata).unwrap();

        // Should get back original data
        assert_eq!(decrypted_metadata.get("public_field"), Some(&json!("not secret")));
        assert_eq!(decrypted_metadata.get("personal_info"), Some(&json!("sensitive data")));
        assert!(!decrypted_metadata.contains_key("encrypted_personal_info"));
    }

    #[test]
    fn test_metadata_roundtrip() {
        let manager = create_test_encryption_manager();
        let mut original_metadata = HashMap::new();
        original_metadata.insert("public".to_string(), json!("public data"));
        original_metadata.insert("personal_info".to_string(), json!({"name": "John", "age": 30}));
        original_metadata.insert("secrets".to_string(), json!(["secret1", "secret2"]));
        original_metadata.insert("number".to_string(), json!(42));

        let encrypted = manager.encrypt_metadata(&original_metadata).unwrap();
        let decrypted = manager.decrypt_metadata(&encrypted).unwrap();

        assert_eq!(decrypted.get("public"), Some(&json!("public data")));
        assert_eq!(decrypted.get("personal_info"), Some(&json!({"name": "John", "age": 30})));
        assert_eq!(decrypted.get("secrets"), Some(&json!(["secret1", "secret2"])));
        assert_eq!(decrypted.get("number"), Some(&json!(42)));
    }

    #[test]
    fn test_key_derivation_consistency() {
        let key1 = "test_encryption_key_32_bytes_long_secure";
        let key2 = "test_encryption_key_32_bytes_long_secure";
        let key3 = "different_encryption_key_32_bytes_long";

        let manager1 = EncryptionManager::new(key1).unwrap();
        let manager2 = EncryptionManager::new(key2).unwrap();
        let manager3 = EncryptionManager::new(key3).unwrap();

        let plaintext = "Test message";
        let encrypted1 = manager1.encrypt(plaintext).unwrap();

        // Same key should be able to decrypt
        assert!(manager2.decrypt(&encrypted1).is_ok());
        assert_eq!(manager2.decrypt(&encrypted1).unwrap(), plaintext);

        // Different key should fail
        assert!(manager3.decrypt(&encrypted1).is_err());
    }

    #[test]
    fn test_encrypted_field_empty() {
        let empty_field = EncryptedField::empty();
        assert!(empty_field.is_empty());
        assert_eq!(empty_field.data, "");
    }

    #[test]
    fn test_sensitive_metadata_field_detection() {
        assert!(EncryptionManager::is_sensitive_metadata_field("personal_info"));
        assert!(EncryptionManager::is_sensitive_metadata_field("private_data"));
        assert!(EncryptionManager::is_sensitive_metadata_field("secrets"));
        assert!(EncryptionManager::is_sensitive_metadata_field("auth_data"));
        
        assert!(!EncryptionManager::is_sensitive_metadata_field("public_field"));
        assert!(!EncryptionManager::is_sensitive_metadata_field("timestamp"));
        assert!(!EncryptionManager::is_sensitive_metadata_field("id"));
    }
}